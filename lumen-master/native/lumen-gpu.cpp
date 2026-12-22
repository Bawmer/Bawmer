// Runs one ONNX model on an NVIDIA card. Microsoft's Node package has no CUDA on Windows, so this small
// program loads the CUDA build of ONNX Runtime from the NVIDIA pack and talks to the app over pipes.
//
//   lumen-gpu <pack folder> <model.onnx> <sources> <segment> <cuda|cpu>
//
// Every reply starts with a status byte: 0 = ok, 1 = error, then u32 length + UTF-8 text. The first reply follows
// session creation. After that: 2*segment floats in, status byte + sources*2*segment floats out.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>
#include "onnxruntime_c_api.h"
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#include <windows.h>
#else
#include <dlfcn.h>
#endif

static const OrtApi* api = nullptr;

static bool readAll(void* p, size_t n) { return fread(p, 1, n, stdin) == n; }
static void writeAll(const void* p, size_t n) { if (fwrite(p, 1, n, stdout) != n) exit(3); }
[[noreturn]] static void fail(const std::string& text) {
  const uint8_t status = 1; const uint32_t n = static_cast<uint32_t>(text.size());
  writeAll(&status, 1); writeAll(&n, 4); writeAll(text.data(), n); fflush(stdout); exit(2);
}
static void check(OrtStatus* s) { if (s) { std::string m = api->GetErrorMessage(s); api->ReleaseStatus(s); fail(m); } }

#ifdef _WIN32
int wmain(int argc, wchar_t** argv) {
  _setmode(_fileno(stdin), _O_BINARY); _setmode(_fileno(stdout), _O_BINARY);
  SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX); // no pop-ups for a missing DLL
#else
int main(int argc, char** argv) {
#endif
  if (argc != 6) fail("usage");
#ifdef _WIN32
  const std::wstring pack = argv[1]; const int sources = _wtoi(argv[3]); const int64_t segment = _wtoi64(argv[4]);
  const bool cuda = std::wstring(argv[5]) == L"cuda";
  SetDllDirectoryW(pack.c_str());
  HMODULE lib = LoadLibraryExW((pack + L"\\onnxruntime.dll").c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
  if (!lib) fail("onnxruntime.dll could not be loaded, Windows error " + std::to_string(GetLastError()));
  if (cuda) {
    // The NVIDIA libraries look for each other by name, some only in the middle of a run. Loading them all now
    // turns a missing or blocked file into a clear message.
    for (const wchar_t* pattern : {L"\\cu*.dll", L"\\nv*.dll"}) {
      WIN32_FIND_DATAW f; HANDLE h = FindFirstFileW((pack + pattern).c_str(), &f);
      if (h == INVALID_HANDLE_VALUE) fail("Failed to load library: the NVIDIA pack is incomplete");
      do {
        if (LoadLibraryExW((pack + L"\\" + f.cFileName).c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH)) continue;
        const DWORD code = GetLastError(); std::string name; for (const wchar_t* c = f.cFileName; *c; c++) name += static_cast<char>(*c);
        fail("Failed to load library " + name + ", error " + std::to_string(code));
      } while (FindNextFileW(h, &f));
      FindClose(h);
    }
  }
  auto base = reinterpret_cast<const OrtApiBase*(ORT_API_CALL*)()>(GetProcAddress(lib, "OrtGetApiBase"));
#else
  const std::string pack = argv[1]; const int sources = atoi(argv[3]); const int64_t segment = atoll(argv[4]);
  const bool cuda = std::string(argv[5]) == "cuda";
  void* lib = dlopen((pack + "/libonnxruntime.so.1").c_str(), RTLD_NOW); if (!lib) fail(dlerror());
  auto base = reinterpret_cast<const OrtApiBase* (*)()>(dlsym(lib, "OrtGetApiBase"));
#endif
  if (!base || !(api = base()->GetApi(ORT_API_VERSION))) fail("The NVIDIA pack does not fit this version of the app.");
  if (sources < 1 || sources > 16 || segment < 1) fail("bad arguments");

  OrtEnv* env; OrtSessionOptions* so; OrtSession* session; OrtMemoryInfo* mem;
  check(api->CreateEnv(ORT_LOGGING_LEVEL_ERROR, "lumen", &env));
  check(api->CreateSessionOptions(&so));
  check(api->SetSessionGraphOptimizationLevel(so, ORT_ENABLE_ALL));
  check(api->DisableMemPattern(so));
  if (cuda) {
    OrtCUDAProviderOptionsV2* o; check(api->CreateCUDAProviderOptions(&o));
    // Settings that keep video memory low enough for small cards; every segment has the same size.
    const char* k[] = {"device_id", "arena_extend_strategy", "cudnn_conv_algo_search", "cudnn_conv_use_max_workspace"};
    const char* v[] = {"0", "kSameAsRequested", "HEURISTIC", "0"};
    check(api->UpdateCUDAProviderOptions(o, k, v, 4));
    check(api->SessionOptionsAppendExecutionProvider_CUDA_V2(so, o)); api->ReleaseCUDAProviderOptions(o);
  }
  check(api->CreateSession(env, argv[2], so, &session));
  check(api->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &mem));
  OrtAllocator* alloc; check(api->GetAllocatorWithDefaultOptions(&alloc));
  char *in, *out; check(api->SessionGetInputName(session, 0, alloc, &in)); check(api->SessionGetOutputName(session, 0, alloc, &out));

  std::vector<float> x(static_cast<size_t>(2 * segment)), y(static_cast<size_t>(sources * 2 * segment));
  const int64_t xs[] = {1, 2, segment}, ys[] = {1, sources, 2, segment}; OrtValue *xv = nullptr, *yv = nullptr;
  check(api->CreateTensorWithDataAsOrtValue(mem, x.data(), x.size() * 4, xs, 3, ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, &xv));
  check(api->CreateTensorWithDataAsOrtValue(mem, y.data(), y.size() * 4, ys, 4, ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, &yv));
  const uint8_t ok = 0; writeAll(&ok, 1); fflush(stdout);
  while (readAll(x.data(), x.size() * 4)) {
    const OrtValue* inputs[] = {xv}; OrtValue* outputs[] = {yv};
    check(api->Run(session, nullptr, &in, inputs, 1, &out, 1, outputs));
    writeAll(&ok, 1); writeAll(y.data(), y.size() * 4); fflush(stdout);
  }
  fflush(stdout);
#ifdef _WIN32
  TerminateProcess(GetCurrentProcess(), 0); // skip CUDA's slow teardown; the driver frees everything
#endif
  return 0;
}

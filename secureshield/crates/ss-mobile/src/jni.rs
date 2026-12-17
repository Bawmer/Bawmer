//! JNI entry points for `com.secureshield.core.NativeCore`.
//!
//! Every function takes and returns strings (JSON) or byte arrays, never
//! pointers: the core is a process-wide singleton. Results are
//! `{"ok":true,"value":...}` or `{"ok":false,"error":"..."}`; a panic is
//! caught and reported the same way, never unwound into the JVM.
//!
//! `unsafe_code` is allowed in this module only because `#[no_mangle]`
//! exports count as unsafe code; there are no `unsafe` blocks here (CI
//! checks this crate for them). See ADR-0017.
#![allow(unsafe_code)]

use crate::core::{Core, CoreError};
use jni::objects::{JByteArray, JClass, JObject, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;

static CORE: OnceLock<Core> = OnceLock::new();

#[cfg(unix)]
static VPN: std::sync::Mutex<Option<crate::vpn::Vpn>> = std::sync::Mutex::new(None);
#[cfg(unix)]
static PENDING: std::sync::Mutex<Option<crate::vpn::Prepared>> = std::sync::Mutex::new(None);

type Out = Result<Value, String>;

fn core() -> Result<&'static Core, String> {
    CORE.get().ok_or_else(|| "core not opened".to_owned())
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn wrap(r: Out) -> String {
    match r {
        Ok(v) => json!({ "ok": true, "value": v }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
    .to_string()
}

/// Run `f`, turning errors and panics into the JSON envelope.
fn run(env: &mut JNIEnv<'_>, f: impl FnOnce(&mut JNIEnv<'_>) -> Out) -> jstring {
    let out = catch_unwind(AssertUnwindSafe(|| f(env)))
        .unwrap_or_else(|_| Err("internal error (panic)".into()));
    env.new_string(wrap(out))
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

fn string(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Result<String, String> {
    if s.is_null() {
        return Ok(String::new());
    }
    env.get_string(s).map(Into::into).map_err(err)
}

fn bytes(env: &JNIEnv<'_>, b: &JByteArray<'_>) -> Result<Vec<u8>, String> {
    env.convert_byte_array(b).map_err(err)
}

fn parse(s: &str) -> Result<Value, String> {
    if s.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(s).map_err(err)
}

/// Pure logic behind `open` (testable without a JVM).
///
/// # Errors
/// Bad directory, database or key list.
pub fn open_core(data_dir: &str, dev_keys_json: &str) -> Out {
    if CORE.get().is_none() {
        let keys: Vec<String> = match parse(dev_keys_json)? {
            Value::Null => Vec::new(),
            v => serde_json::from_value(v).map_err(err)?,
        };
        let c = Core::open(
            std::path::Path::new(data_dir),
            &keys,
            ss_account::Kdf::default(),
        )
        .map_err(err)?;
        let _ = CORE.set(c);
    }
    Ok(core()?.status())
}

/// Dispatch a call by name with JSON arguments (testable without a JVM).
///
/// # Errors
/// Unknown call, bad arguments, core errors.
pub fn call(name: &str, args: &Value) -> Out {
    let c = core()?;
    let s = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let ce = |x: CoreError| x.to_string();
    match name {
        "status" => Ok(c.status()),
        "checkUrl" => Ok(c.check_url(&s("url"))),
        "setWebSettings" => c.set_web_settings(args).map_err(ce),
        "account" => {
            let a: ss_ipc::AccountAction = serde_json::from_value(args.clone()).map_err(err)?;
            Ok(c.account(a))
        }
        "tick" => Ok(c.tick().unwrap_or(Value::Null)),
        "updateDefinitions" => c.update_definitions().map_err(ce),
        "setServer" => {
            let keys: Vec<String> =
                serde_json::from_value(args.get("license_keys").cloned().unwrap_or(json!([])))
                    .map_err(err)?;
            c.set_server(&s("url"), &keys)
                .map(|()| Value::Null)
                .map_err(ce)
        }
        "cloudLookup" => {
            let h: Vec<String> =
                serde_json::from_value(args.get("hashes").cloned().unwrap_or_default())
                    .map_err(err)?;
            Ok(c.cloud_lookup(&h))
        }
        "scanPath" => c
            .scan_path(std::path::Path::new(&s("path")), &s("name"))
            .map_err(ce),
        "antitheftPoll" => c.antitheft_poll().map_err(ce),
        "antitheftReport" => {
            let id = args.get("id").and_then(Value::as_i64).ok_or("id")?;
            c.antitheft_report(
                id,
                &s("status"),
                args.get("location").filter(|v| !v.is_null()),
            )
            .map_err(ce)?;
            Ok(Value::Null)
        }
        "vpnGateways" => Ok(c.vpn_gateways()),
        "vpnChinaMode" => Ok(json!(c.vpn_china_mode())),
        "vpnSetChinaMode" => c
            .vpn_set_china_mode(args["on"].as_bool().unwrap_or(false))
            .map(|()| Value::Null)
            .map_err(ce),
        "vpnSetDemoHost" => c
            .vpn_set_demo_host(&s("host"))
            .map(|()| Value::Null)
            .map_err(ce),
        #[cfg(unix)]
        "vpnPlan" => {
            let req: crate::vpn::Request = serde_json::from_value(args.clone()).map_err(err)?;
            let p = crate::vpn::plan(c, &req).map_err(ce)?;
            let v = serde_json::to_value(&p.plan).map_err(err)?;
            *crate::core::lock(&PENDING) = Some(p);
            Ok(v)
        }
        #[cfg(unix)]
        "vpnStatus" => Ok(vpn_status(c)),
        #[cfg(unix)]
        "vpnStop" => {
            if let Some(v) = crate::core::lock(&VPN).take() {
                let _ = c.store().map(|st| v.account(&st, false));
                v.stop();
            }
            Ok(Value::Null)
        }
        _ => Err(format!("unknown call {name}")),
    }
}

#[cfg(unix)]
fn vpn_status(c: &Core) -> Value {
    let mut g = crate::core::lock(&VPN);
    let Some(v) = g.as_ref() else {
        return json!({ "running": false });
    };
    let free = c.tier() == "free";
    let exhausted = c.store().is_ok_and(|st| v.account(&st, free));
    if exhausted {
        if let Some(v) = g.take() {
            v.stop();
        }
        return json!({ "running": false, "stopped": "quota_exhausted" });
    }
    v.status(&c.filter)
}

/// Start the interface planned by the last `vpnPlan` on `fd`.
#[cfg(unix)]
fn vpn_start(c: &Core, fd: i32, protect: impl FnOnce(i32) -> bool) -> Out {
    let p = crate::core::lock(&PENDING)
        .take()
        .ok_or("call vpnPlan first")?;
    let mut g = crate::core::lock(&VPN);
    if let Some(old) = g.take() {
        old.stop();
    }
    let v = crate::vpn::Vpn::start(c, p, fd, protect).map_err(err)?;
    let plan = serde_json::to_value(v.plan()).map_err(err)?;
    *g = Some(v);
    Ok(plan)
}

/// Open the core on the app's data directory (idempotent); returns status.
#[no_mangle]
pub extern "system" fn Java_com_secureshield_core_NativeCore_open<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    data_dir: JString<'l>,
    dev_keys: JString<'l>,
) -> jstring {
    run(&mut env, |env| {
        let d = string(env, &data_dir)?;
        let k = string(env, &dev_keys)?;
        open_core(&d, &k)
    })
}

/// Generic call: `name` plus JSON arguments.
#[no_mangle]
pub extern "system" fn Java_com_secureshield_core_NativeCore_call<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    name: JString<'l>,
    args: JString<'l>,
) -> jstring {
    run(&mut env, |env| {
        let n = string(env, &name)?;
        let a = parse(&string(env, &args)?)?;
        call(&n, &a)
    })
}

/// Install a signed signature bundle (optionally only when newer).
#[no_mangle]
pub extern "system" fn Java_com_secureshield_core_NativeCore_installBundle<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    data: JByteArray<'l>,
    only_if_newer: jni::sys::jboolean,
) -> jstring {
    run(&mut env, |env| {
        let b = bytes(env, &data)?;
        let c = core()?;
        if only_if_newer == 0 {
            c.install_bundle(&b).map(|v| json!(v)).map_err(err)
        } else {
            c.install_if_newer(&b).map(|v| json!(v)).map_err(err)
        }
    })
}

/// Scan an in-memory item.
#[no_mangle]
pub extern "system" fn Java_com_secureshield_core_NativeCore_scanBytes<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    name: JString<'l>,
    data: JByteArray<'l>,
) -> jstring {
    run(&mut env, |env| {
        let n = string(env, &name)?;
        let b = bytes(env, &data)?;
        core()?.scan_bytes(&n, &b).map_err(err)
    })
}

/// Start the planned interface on `fd`; `service` is the `VpnService` whose
/// `protect(int)` excludes the tunnel socket.
#[no_mangle]
pub extern "system" fn Java_com_secureshield_core_NativeCore_vpnStart<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    fd: jint,
    service: JObject<'l>,
) -> jstring {
    run(&mut env, |env| {
        #[cfg(unix)]
        {
            let c = core()?;
            vpn_start(c, fd, |sock| {
                env.call_method(
                    &service,
                    "protect",
                    "(I)Z",
                    &[jni::objects::JValue::Int(sock)],
                )
                .and_then(jni::objects::JValueGen::z)
                .unwrap_or(false)
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (env, fd, service);
            Err("not supported".into())
        }
    })
}

/// Library version (for the About screen and a load check).
#[no_mangle]
pub extern "system" fn Java_com_secureshield_core_NativeCore_version<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    env.new_string(env!("CARGO_PKG_VERSION"))
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

#[cfg(all(test, unix))]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use std::os::fd::IntoRawFd;

    #[test]
    fn envelope_dispatch_and_errors() {
        assert!(wrap(Ok(json!(1))).contains("\"ok\":true"));
        assert_eq!(parse("  ").unwrap(), Value::Null);
        assert!(parse("{").is_err());
        let d = tempfile::tempdir().unwrap();
        let st = open_core(d.path().to_str().unwrap(), "[]").unwrap();
        assert_eq!(st["version"], env!("CARGO_PKG_VERSION"));
        assert!(open_core("/nonexistent-ignored", "").is_ok(), "singleton");
        assert!(call("nope", &Value::Null).unwrap_err().contains("unknown"));
        let v = call("checkUrl", &json!({"url": "https://example.org/"})).unwrap();
        assert_eq!(v["action"], "allow");
        assert_eq!(call("vpnStatus", &Value::Null).unwrap()["running"], false);
        assert!(call("account", &json!({"action": "status"})).is_ok());
        assert!(call("cloudLookup", &json!({"hashes": []})).is_ok());
        assert!(call("antitheftReport", &json!({})).is_err());
        assert!(call("scanPath", &json!({"path": "/nonexistent"})).is_err());
        let p = call("vpnPlan", &json!({"mode": "dns"})).unwrap();
        assert_eq!(p["mode"], "dns");
        let (a, b) = std::os::unix::net::UnixDatagram::pair().unwrap();
        let started = vpn_start(core().unwrap(), b.into_raw_fd(), |_| true).unwrap();
        assert_eq!(started["mode"], "dns");
        assert_eq!(call("vpnStatus", &Value::Null).unwrap()["running"], true);
        assert!(vpn_start(core().unwrap(), -1, |_| true).is_err(), "no plan");
        call("vpnStop", &Value::Null).unwrap();
        drop(a);
        assert!(call("tick", &Value::Null).is_ok());
        assert!(call("setServer", &json!({"url": "http://evil.example"})).is_err());
        if !cfg!(feature = "dev-trust-store") {
            // The test-only trust store also allows plain http to localhost.
            assert!(call("setServer", &json!({"url": "http://127.0.0.1:9"})).is_err());
        }
        assert!(call("setServer", &json!({"url": "https://account.example"})).is_ok());
    }
}

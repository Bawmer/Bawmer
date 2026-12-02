/*
 * SecureShield baseline rule set (MIT licensed, authored in-house).
 * Metadata contract (read by ss-engine):
 *   name       detection name shown to the user (defaults to the rule id)
 *   severity   malicious | suspicious | pup        (default malicious)
 *   confidence 0..100                              (default 100 malicious, 75 otherwise)
 * NOTE: this is a demo baseline, not a production malware feed (risk R-03).
 */
import "pe"

rule EICAR_Test_File {
  meta:
    name = "EICAR-Test-File"
    severity = "malicious"
    description = "Industry-standard harmless anti-malware test file"
  strings:
    $head = { 58 35 4F 21 50 25 40 41 50 5B 34 5C 50 5A 58 35 34 28 50 5E 29 37 43 43 29 37 7D 24 }
    $body = "EICAR-STANDARD-ANTIVIRUS-TEST-FILE!"
  condition:
    $head at 0 and $body in (0..68) and filesize < 128
}

rule SecureShield_PUP_Test_File {
  meta:
    name = "SecureShield-PUP-Test"
    severity = "pup"
    description = "Harmless marker used to test the PUP workflow"
  strings:
    $m = "SECURESHIELD-PUP-TEST-FILE"
  condition:
    $m at 0
}

rule SecureShield_Malicious_Test_File {
  meta:
    name = "SecureShield-Malicious-Test"
    severity = "malicious"
    description = "Harmless marker that exercises auto-quarantine without tripping other AV products (unlike EICAR)"
  strings:
    $m = "SECURESHIELD-MALICIOUS-TEST-FILE"
  condition:
    $m at 0
}

rule Ransom_Note_Generic {
  meta:
    name = "Ransom.Note.Generic"
    severity = "suspicious"
    confidence = 70
  strings:
    $a = "your files have been encrypted" nocase ascii wide
    $b = "bitcoin" nocase ascii wide
    $c = ".onion" nocase ascii wide
    $d = "decrypt" nocase ascii wide
  condition:
    filesize < 64KB and $a and 2 of ($b, $c, $d)
}

rule Shell_Reverse_Shell_OneLiner {
  meta:
    name = "Script.ReverseShell"
    severity = "suspicious"
    confidence = 80
  strings:
    $bash = /bash -i >& ?\/dev\/tcp\/[0-9a-z.\-]+\/[0-9]{1,5}/
    $nc   = /nc(at)? (-e|-c) \/bin\/(ba)?sh [0-9a-z.\-]+ [0-9]{1,5}/
    $py   = "socket.socket(" ascii
    $py2  = "pty.spawn(" ascii
  condition:
    $bash or $nc or ($py and $py2)
}

rule PE_Process_Injection_Imports {
  meta:
    name = "Heur.PE.InjectionImports"
    severity = "suspicious"
    confidence = 55
  condition:
    pe.is_pe and
    pe.imports("kernel32.dll", "VirtualAllocEx") and
    pe.imports("kernel32.dll", "WriteProcessMemory") and
    (pe.imports("kernel32.dll", "CreateRemoteThread") or pe.imports("ntdll.dll", "NtCreateThreadEx"))
}

rule Office_VBA_AutoExec {
  meta:
    name = "Macro.AutoExec"
    severity = "suspicious"
    confidence = 60
  strings:
    $vba = "VBA" ascii wide
    $a1 = "AutoOpen" nocase ascii wide
    $a2 = "Auto_Open" nocase ascii wide
    $a3 = "Document_Open" nocase ascii wide
    $a4 = "Workbook_Open" nocase ascii wide
    $s1 = "Shell" ascii wide
    $s2 = "CreateObject" ascii wide
    $s3 = "URLDownloadToFile" nocase ascii wide
    $s4 = "powershell" nocase ascii wide
  condition:
    uint32(0) == 0xE011CFD0 and $vba and any of ($a*) and any of ($s*)
}

//! `ss-api` — run the SecureShield account backend.
//!
//! ```text
//! ss-api serve                     migrate, then serve (SS_API_* variables)
//! ss-api migrate                   apply database migrations
//! ss-api seed <signatures-dir>     load hashes.json and breaches.json
//! ss-api keygen                    print a new license seed and its public key
//! ss-api keygen <seed-file>        create the seed file once (0600); print the public key
//! ss-api grant-lifetime <email>    give an account a Lifetime licence (owner, support, gifts)
//! ss-api replay <paddle|stripe> <event.json> [base-url]
//!                                  sign a fixture with the webhook secret and post it
//! ```

use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: ss-api serve | migrate | seed <signatures-dir> | keygen [seed-file] | grant-lifetime <email> | replay <paddle|stripe> <event.json> [base-url]");
    ExitCode::from(2)
}

fn app() -> Result<std::sync::Arc<ss_api::App>, String> {
    ss_api::App::new(ss_api::Config::from_env()?)
}

/// Creates the seed file if it does not exist (never overwrites a key) and
/// returns the public key for it.
fn keygen_file(path: &std::path::Path) -> Result<String, String> {
    use std::io::Write as _;
    if !path.exists() {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        writeln!(f, "{}", ss_api::license::new_seed()).map_err(|e| e.to_string())?;
    }
    let seed = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let key = ss_api::license::Key::from_hex(seed.trim())?;
    Ok(key.public_hex())
}

fn replay(provider: &str, file: &str, base: &str) -> Result<String, String> {
    let body = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs(),
    )
    .map_err(|e| e.to_string())?;
    let (var, header, value) = match provider {
        "paddle" => {
            let s = std::env::var("SS_API_PADDLE_WEBHOOK_SECRET")
                .map_err(|_| "SS_API_PADDLE_WEBHOOK_SECRET is not set")?;
            (
                "paddle",
                "Paddle-Signature",
                format!("ts={now};h1={}", ss_api::billing::sign(&s, now, ':', &body)),
            )
        }
        "stripe" => {
            let s = std::env::var("SS_API_STRIPE_WEBHOOK_SECRET")
                .map_err(|_| "SS_API_STRIPE_WEBHOOK_SECRET is not set")?;
            (
                "stripe",
                "Stripe-Signature",
                format!("t={now},v1={}", ss_api::billing::sign(&s, now, '.', &body)),
            )
        }
        _ => return Err("provider is paddle or stripe".into()),
    };
    let url = format!("{}/v1/webhooks/{var}", base.trim_end_matches('/'));
    match ureq::post(&url)
        .set(header, &value)
        .set("Content-Type", "application/json")
        .send_bytes(&body)
    {
        Ok(r) => Ok(format!(
            "{} {}",
            r.status(),
            r.into_string().unwrap_or_default()
        )),
        Err(ureq::Error::Status(code, r)) => {
            Err(format!("{code} {}", r.into_string().unwrap_or_default()))
        }
        Err(e) => Err(e.to_string()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["keygen"] = a.as_slice() {
        let seed = ss_api::license::new_seed();
        let key = ss_api::license::Key::from_hex(&seed).expect("fresh seed");
        println!("seed (secret, SS_API_LICENSE_SEED_FILE): {seed}");
        println!(
            "public key (pin in the client):          {}",
            key.public_hex()
        );
        println!("kid:                                     {}", key.kid);
        return ExitCode::SUCCESS;
    }
    if let ["keygen", path] = a.as_slice() {
        return match keygen_file(std::path::Path::new(path)) {
            Ok(public) => {
                println!("{public}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ss-api: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if let ["replay", provider, file, rest @ ..] = a.as_slice() {
        let base = rest.first().copied().unwrap_or("http://127.0.0.1:8080");
        return match replay(provider, file, base) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ss-api: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("ss-api: {e}");
            return ExitCode::FAILURE;
        }
    };
    let res: Result<(), String> = rt.block_on(async {
        match a.as_slice() {
            ["serve"] => {
                let app = app()?;
                let v = ss_api::db::migrate(&app).await.map_err(|e| e.message)?;
                eprintln!("schema version {v}");
                ss_api::reputation::refresh_bloom(&app)
                    .await
                    .map_err(|e| e.message)?;
                ss_api::serve(app).await.map_err(|e| e.to_string())
            }
            ["migrate"] => {
                let v = ss_api::db::migrate(&*app()?).await.map_err(|e| e.message)?;
                println!("schema version {v}");
                Ok(())
            }
            ["seed", dir] => {
                let app = app()?;
                ss_api::db::migrate(&app).await.map_err(|e| e.message)?;
                let dir = std::path::Path::new(dir);
                let read =
                    |f: &str| std::fs::read_to_string(dir.join(f)).map_err(|e| format!("{f}: {e}"));
                let n = ss_api::reputation::seed_hashes(&app, &read("hashes.json")?, "signatures")
                    .await?;
                let (b, k) =
                    ss_api::reputation::seed_breaches(&app, &read("breaches.json")?).await?;
                println!("{n} hashes, {b} breaches, {k} address keys");
                Ok(())
            }
            ["grant-lifetime", email] => {
                let app = app()?;
                ss_api::db::migrate(&app).await.map_err(|e| e.message)?;
                let uid = ss_api::billing::grant_lifetime_manual(&app, email)
                    .await
                    .map_err(|e| e.message)?;
                println!("Lifetime licence granted to account {uid}");
                Ok(())
            }
            _ => Err(String::new()),
        }
    });
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is_empty() => usage(),
        Err(e) => {
            eprintln!("ss-api: {e}");
            ExitCode::FAILURE
        }
    }
}

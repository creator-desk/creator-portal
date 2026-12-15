//! The phone copy on its way to the owner's Drive: one file, in one folder,
//! replaced in place. Google's `drive.file` permission lets it see only
//! files this app made. The sign-in is pk-cli-drive's, kept in its sealed
//! vault; nothing here reads a platform's sign-in or calls its tool.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pk_cli_auth::vault::Vault;
use pk_cli_core::CliError;
use pk_cli_drive::google::{DriveCli, DriveSpec, Scope};
use pk_cli_drive::RemoteStore;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::kept;
use crate::paths::APP;
use crate::phone;
use crate::runner::FileLock;
use crate::store::{self, Store};

/// How these commands are mounted, for what they tell the person to run.
const DRIVE_COMMAND: &str = "creator-portal drive";
/// The Drive profile used when none is named.
pub const PROFILE: &str = "portal";
/// The file on Drive. The phone page looks for this name.
pub const FILE: &str = "creator-portal.json.gz";
const SCHEMA: &str = "creator-portal-published/v1";
const LOCK: &str = "_publish";

/// The last upload and the last try, for `publish status`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Published {
    pub last_try: Option<String>,
    pub last_ok: Option<String>,
    /// The size of the last one uploaded.
    pub bytes: Option<usize>,
    /// Why the last try failed.
    pub problem: Option<String>,
}

fn record(data: &Path) -> std::path::PathBuf {
    data.join("published.json")
}

pub fn status(data: &Path) -> Published {
    kept::read(&record(data), "/schema", SCHEMA, "publish again")
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v["last"].clone()).ok())
        .unwrap_or_default()
}

fn drive_cli(vault: Option<Arc<Vault>>) -> Result<DriveCli, CliError> {
    let cli = DriveCli::new(APP, env!("CARGO_PKG_VERSION"), DRIVE_COMMAND)?
        .default_scopes(&[Scope::File]);
    Ok(match vault {
        Some(v) => cli.with_vault(v),
        None => cli,
    })
}

/// The profile a `drive` command is about: the one named, else (unless the
/// library's own variable names one) the portal's.
pub fn profile(named: Option<&str>) -> Option<&str> {
    named.or_else(|| {
        std::env::var_os("CREATOR_PORTAL_DRIVE_PROFILE")
            .is_none()
            .then_some(PROFILE)
    })
}

/// The `drive` commands.
pub fn drive() -> Result<DriveCli, CliError> {
    drive_cli(None)
}

/// The Drive commands for a run nobody is watching: what needs a person (a
/// Keychain dialog) is an error, and no dialog is raised.
pub fn unwatched() -> Result<DriveCli, CliError> {
    let vault = Arc::new(DriveCli::default_vault(APP)?);
    match vault.load_key_quietly()?.failure() {
        Some(e) => Err(e),
        None => drive_cli(Some(vault)),
    }
}

/// Where the copy goes (`phone_drive`).
fn folder(cfg: &Config) -> Result<DriveSpec, CliError> {
    match &cfg.phone_drive {
        Some(spec) => DriveSpec::parse(spec),
        None => Err(CliError::Usage("no Drive folder is set for the phone copy".into()).with_remedy(
            format!("make one with `{DRIVE_COMMAND} folder create --profile {PROFILE} \"Creator portal\"`, then `creator-portal config set phone_drive <the gdrive: address it prints>`"),
        )),
    }
}

/// Make the copy and upload it. `scheduled`: nobody is watching.
pub fn publish(
    cfg: &Config,
    store: &Store,
    data: &Path,
    scheduled: bool,
) -> Result<Published, CliError> {
    let connect = || if scheduled { unwatched() } else { drive() };
    publish_with(cfg, store, data, connect)
}

fn publish_with(
    cfg: &Config,
    store: &Store,
    data: &Path,
    connect: impl FnOnce() -> Result<DriveCli, CliError>,
) -> Result<Published, CliError> {
    let spec = folder(cfg)?;
    let _one = FileLock::acquire(data, LOCK, Duration::from_secs(1))?.ok_or_else(|| {
        CliError::Other("the phone copy is being uploaded by another run; try again later".into())
    })?;
    let upload = || -> Result<usize, CliError> {
        let bytes = phone::packed(&phone::document(cfg, store, data)?)?;
        let drive = connect()?.drive(&spec)?;
        drive.write_many(&[(FILE, &bytes)])?;
        Ok(bytes.len())
    };
    let now = store::now();
    let done = upload();
    let last = match &done {
        Ok(n) => Published {
            last_try: Some(now.clone()),
            last_ok: Some(now),
            bytes: Some(*n),
            problem: None,
        },
        Err(e) => Published {
            last_try: Some(now),
            problem: Some(e.to_string()),
            ..status(data)
        },
    };
    let noted = kept::write(
        &record(data),
        &serde_json::json!({"schema": SCHEMA, "last": last}),
    );
    done.and(noted).map(|()| last)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pk_cli_auth::vault::MemoryKeys;
    use pk_cli_config::profile::ProfileName;
    use pk_cli_drive::google::fake::{FakeDrive, When, CLIENT_JSON, ROOT_ID};
    use pk_cli_drive::google::{DriveCommand, LoginArgs, ProfileStore, Retry};
    use std::io::Read;

    /// A fake Drive and a signed-in profile, its keys in memory.
    pub(crate) struct Fake {
        pub(crate) drive: FakeDrive,
        dir: tempfile::TempDir,
        keys: Arc<MemoryKeys>,
    }

    impl Fake {
        pub(crate) fn signed_in() -> Fake {
            let f = Fake {
                drive: FakeDrive::start(),
                dir: tempfile::tempdir().unwrap(),
                keys: Arc::new(MemoryKeys::default()),
            };
            let client = f.dir.path().join("client.json");
            std::fs::write(&client, CLIENT_JSON).unwrap();
            let login = DriveCommand::Login(LoginArgs {
                client_file: Some(client),
                wait: 1,
                ..LoginArgs::default()
            });
            f.cli().run(&login, Some(PROFILE), true, false).unwrap();
            f
        }

        pub(crate) fn cli(&self) -> DriveCli {
            let d = self.dir.path();
            drive_cli(Some(Arc::new(Vault::new(
                Arc::clone(&self.keys),
                d.join("vault"),
            ))))
            .unwrap()
            .with_profiles(ProfileStore::at(d.join("drive.json")))
            .with_lock(d.join("refresh.lock"))
            .with_endpoints(self.drive.endpoints())
            .with_retry(Retry::IMMEDIATE)
            // The "browser" follows the fake's consent to the sign-in's own
            // listener.
            .with_browser(|url| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let _ = reqwest::blocking::get(url);
                });
                true
            })
        }

        fn publish(&self) -> Result<Published, CliError> {
            let data = self.dir.path().join("data");
            let spec = DriveSpec::new(ProfileName::parse(PROFILE).unwrap(), ROOT_ID).unwrap();
            let cfg = Config {
                phone_drive: Some(spec.to_string()),
                ..Config::default()
            };
            let store = Store::open(&data).unwrap();
            publish_with(&cfg, &store, &data, || Ok(self.cli()))
        }
    }

    #[test]
    fn the_copy_replaces_the_last_one_and_is_the_document() {
        let f = Fake::signed_in();
        let first = f.publish().unwrap();
        assert!(first.last_ok.is_some() && first.problem.is_none());
        f.publish().unwrap();
        assert_eq!(f.drive.count("", FILE), 1, "one file, replaced in place");

        let mut text = String::new();
        flate2::read::GzDecoder::new(&f.drive.content(FILE).unwrap()[..])
            .read_to_string(&mut text)
            .unwrap();
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["schema"], phone::SCHEMA);
    }

    #[test]
    fn a_failed_upload_is_said_and_the_last_good_one_still_dated() {
        let f = Fake::signed_in();
        let good = f.publish().unwrap();
        f.drive.fail_next(
            "/drive/v3/files",
            403,
            "insufficientFilePermissions",
            9,
            When::Before,
        );
        assert!(f.publish().is_err());
        let now = status(&f.dir.path().join("data"));
        assert_eq!(now.last_ok, good.last_ok);
        assert!(now.problem.is_some());
    }

    #[test]
    fn with_no_folder_set_nothing_is_made_or_asked() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let connect = || panic!("asked for a sign-in");
        let e = publish_with(&Config::default(), &store, dir.path(), connect).unwrap_err();
        assert!(matches!(e.base(), CliError::Usage(_)), "{e}");
    }
}

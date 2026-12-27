//! Host configuration that points a sandboxed `vk watch` at the stand-in.

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use super::StubGitHub;
use crate::watch_support::WatchSandbox;

impl StubGitHub {
    /// Point the sandbox's trusted host configuration at this stub.
    ///
    /// Writes `watch-host.toml` and an owner-only copy of the throwaway key
    /// into the sandbox's configuration directory, with a polling interval
    /// short enough for tests.
    ///
    /// # Errors
    ///
    /// Returns an error when the files cannot be written.
    pub fn configure(&self, sandbox: &WatchSandbox) -> std::io::Result<()> {
        let directory = sandbox.home().join(".config").join("vk");
        Dir::create_ambient_dir_all(&directory, ambient_authority())?;
        let config = Dir::open_ambient_dir(&directory, ambient_authority())?;
        let fixtures = Dir::open_ambient_dir(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/watch"),
            ambient_authority(),
        )?;
        let key = fixtures.read_to_string("throwaway-app-key.private.txt")?;
        config.write("app-key.txt", key)?;
        restrict_to_owner(&config, "app-key.txt")?;
        let host = format!(
            concat!(
                "app_id = 6169914\n",
                "private_key_path = \"app-key.txt\"\n",
                "api_origin = \"{}\"\n",
                "poll_interval_min = \"20ms\"\n",
                "poll_interval_max = \"40ms\"\n",
            ),
            self.origin()
        );
        config.write("watch-host.toml", host)
    }
}

/// Remove group and other access, as `vk watch` requires of a key.
#[cfg(unix)]
fn restrict_to_owner(directory: &Dir, name: &str) -> std::io::Result<()> {
    use cap_std::fs::{Permissions, PermissionsExt};

    directory.set_permissions(name, Permissions::from_mode(0o600))
}

/// Platforms without permission bits need no restriction.
#[cfg(not(unix))]
fn restrict_to_owner(_directory: &Dir, _name: &str) -> std::io::Result<()> {
    Ok(())
}

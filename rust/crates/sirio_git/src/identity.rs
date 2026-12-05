//! Who the user is, as git's own configuration says.

use std::path::Path;

use crate::git;

/// The `user.name` git resolves for `dir`: the repository's own setting, else the global or
/// system one. `None` when none is set, the value is blank, or git cannot be run.
///
/// Reads the configured value directly (`config --get`, which exits 1 when the key is unset), the
/// way [`crate::remote_url`] reads a remote's.
pub fn user_name(dir: &Path) -> Option<String> {
    let output = git::run_accepting(&["config", "--get", "user.name"], dir, &[0]).ok()?;
    let name = output.stdout_string().trim().to_owned();
    (!name.is_empty()).then_some(name)
}

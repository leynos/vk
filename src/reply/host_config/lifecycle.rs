//! Apply the lifecycle identity policy without reading the process environment.

use super::super::valid_login;

/// Invoke the account source at most once and only after explicit trust.
/// A configured override wins even when invalid; falling back could exclude
/// a different identity from the one the operator specified.
pub(super) async fn resolve(
    configured: Option<String>,
    is_trusted: bool,
    lookup: impl AsyncFnOnce() -> Result<String, &'static str>,
) -> Result<String, &'static str> {
    let login = match configured {
        Some(name) => name,
        None if is_trusted => lookup().await?,
        None => return Err("lifecycle_identity_untrusted"),
    };
    if !valid_login(&login) {
        return Err("invalid_lifecycle_login");
    }
    Ok(login)
}

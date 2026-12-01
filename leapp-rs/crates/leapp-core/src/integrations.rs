//! Create of AWS SSO integrations (spec 11.4, 14.6).

use uuid::Uuid;

use crate::error::{Error, Field, Result};
use crate::model::{Integration, IntegrationId, NewIntegration};
use crate::{Leapp, regions, required, store};

impl Leapp {
    /// Adds an integration with no login. The checks are in the order of the form fields: the
    /// alias must not be empty; the portal URL (trimmed) must start with `https://` or `http://`
    /// and have a host; the portal region must be one of `regions::REGIONS`.
    pub fn create_integration(&self, req: NewIntegration) -> Result<IntegrationId> {
        let alias = required(Field::Alias, &req.alias)?;
        let portal_url = check_portal_url(&req.portal_url)?;
        check_portal_region(&req.portal_region)?;

        let id = Uuid::new_v4();
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        next.integrations.push(Integration {
            id,
            alias: alias.to_string(),
            portal_url: portal_url.to_string(),
            portal_region: req.portal_region.clone(),
            session_region: None,
            access_token_expiration: None,
        });
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(id)
    }
}

/// The trimmed portal URL, if it starts with `https://` or `http://` and has a host. It is used
/// as typed: no redirect is followed (F45-D11).
fn check_portal_url(url: &str) -> Result<&str> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host = rest.and_then(|r| r.split(['/', '?', '#']).next());
    let valid = host.is_some_and(|h| !h.is_empty()) && !url.chars().any(char::is_whitespace);
    if !valid {
        return Err(Error::InvalidInput {
            field: Field::PortalUrl,
            message: "must start with https://".into(),
        });
    }
    Ok(url)
}

fn check_portal_region(region: &str) -> Result<()> {
    if !regions::REGIONS.contains(&region) {
        return Err(Error::InvalidInput {
            field: Field::PortalRegion,
            message: format!("unknown region \"{region}\""),
        });
    }
    Ok(())
}

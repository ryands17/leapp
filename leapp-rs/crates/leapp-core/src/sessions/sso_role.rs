//! Credentials of an SSO Role session (spec 11.3): `GetRoleCredentials` with the access token of
//! its integration.

use super::iam_user::{Issued, session_region};
use crate::Leapp;
use crate::aws_files::SectionBody;
use crate::error::{Error, Result};
use crate::model::{Session, SessionKind};
use crate::sessions::Interaction;
use crate::sso::{RoleCall, RoleKeys, role_credentials};

impl Leapp {
    /// Temporary credentials for an SSO Role session. It gets the access token of the
    /// integration (a login if it has none that is valid), then calls `GetRoleCredentials` in the
    /// portal region. The credentials are not cached: each call gets new ones.
    ///
    /// If AWS refuses the token (`UnauthorizedException`), the token is forgotten, the
    /// integration logs in again one time and the call is sent again; a second refusal is
    /// returned. Other errors do not log in again (F45-D9).
    pub(crate) async fn sso_role_credentials(
        &self,
        session: &Session,
        interaction: Interaction,
    ) -> Result<Issued> {
        let SessionKind::SsoRole {
            account_id,
            role_name,
            integration_id,
            ..
        } = &session.kind
        else {
            return Err(Error::WrongSessionType(session.id));
        };
        let portal_region = {
            let state = self.state.lock().unwrap();
            state
                .ws
                .integration(*integration_id)
                .ok_or(Error::IntegrationNotFound(*integration_id))?
                .portal_region
                .clone()
        };
        let client = self.portal_client(&portal_region);
        let mut logged_in_again = false;
        let keys = loop {
            let token = self.sso_token(*integration_id, interaction).await?;
            // After `shutdown` began, no new call to AWS.
            if self.state.lock().unwrap().closing {
                return Err(Error::Closing);
            }
            match role_credentials(&client, &token, account_id, role_name).await? {
                RoleCall::Keys(keys) => break keys,
                RoleCall::Unauthorized(e) if logged_in_again => return Err(e),
                RoleCall::Unauthorized(_) => {
                    self.forget_sso_token(*integration_id, &token)?;
                    // A refresh never logs in: the user logs in on the next start.
                    if interaction == Interaction::Never {
                        return Err(Error::SsoLoginNeeded(*integration_id));
                    }
                    logged_in_again = true;
                }
            }
        };
        let RoleKeys {
            access_key_id,
            secret_access_key,
            session_token,
            expiration,
        } = keys;
        Ok(Issued {
            body: SectionBody {
                access_key_id,
                secret_access_key,
                session_token,
                region: session_region(session),
            },
            expiration,
            fresh: false,
        })
    }
}

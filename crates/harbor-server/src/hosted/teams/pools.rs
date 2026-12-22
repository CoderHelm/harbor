//! The password accounts of teams: a Cognito user pool for each, made when the team is.
//!
//! A pool of its own means that nobody who looks after one team can switch off, or reset the
//! second step of, somebody who also works for another, and that being signed in at one
//! team's page says nothing at another's. Every step here can be done twice.

use std::collections::HashMap;

use aws_sdk_cognitoidentityprovider::Client;
use aws_sdk_cognitoidentityprovider::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_cognitoidentityprovider::types::{
    AccountRecoverySettingType, AdminCreateUserConfigType, AuthFactorType, EmailConfigurationType, EmailSendingAccountType, ExplicitAuthFlowsType,
    MessageTemplateType, OAuthFlowType, PasswordPolicyType, PreventUserExistenceErrorTypes, RecoveryOptionNameType, RecoveryOptionType, SignInPolicyType,
    SoftwareTokenMfaConfigType, TimeUnitsType, TokenValidityUnitsType, UserPoolMfaType, UserPoolPolicyType, UserPoolTierType, UserVerificationType,
    UsernameAttributeType, VerifiedAttributeType, WebAuthnConfigurationType, WebAuthnFactorConfigurationType,
};
use uuid::Uuid;

use crate::directory::{Keep, Kept, OWN, Own, PASSWORD, Told, Trouble, TroubleKind, trouble};
use crate::signin::PasswordPage;

/// Written down before a pool is made, so that one whose maker was cut off is found again.
const BEGUN: &str = "begun";
const CLIENT: &str = "back-office";

pub struct Pools {
    pub client: Client,
    /// The install, which every pool is named and tagged with.
    pub install: String,
    pub region: String,
    /// Who the emails about accounts come from, and the identity in SES that may send them.
    pub from: String,
    pub from_arn: String,
}

fn failed<E: ProvideErrorMetadata, R>(what: &str) -> impl Fn(SdkError<E, R>) -> Trouble + '_
where
    SdkError<E, R>: ProvideErrorMetadata,
{
    move |e| {
        let code = e.code().unwrap_or("NoAnswer").to_string();
        if code == "LimitExceededException" {
            // Nothing here helps but asking AWS for more.
            tracing::error!(alarm = "no_more_teams", what, "AWS allows no more of these");
            return trouble(TroubleKind::Setup, format!("AWS allows no more teams on this server ({what})."));
        }
        let busy = matches!(
            code.as_str(),
            "TooManyRequestsException" | "ThrottlingException" | "InternalErrorException" | "ConcurrentModificationException" | "NoAnswer"
        );
        tracing::warn!(what, code, "AWS did not make a part of a team's accounts");
        trouble(if busy { TroubleKind::Unreachable } else { TroubleKind::Setup }, format!("AWS did not make the accounts yet ({what}, {code})."))
    }
}

fn built<T, E: std::error::Error + Send + Sync + 'static>(made: Result<T, E>) -> Told<T> {
    made.map_err(|e| anyhow::Error::from(e).into())
}

/// A name as it can stand in the HTML of an invitation, where braces mean something to AWS.
fn plain(name: &str) -> String {
    name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace(['{', '}'], "")
}

impl Pools {
    pub(crate) async fn open(&self, keep: &Keep, team: Uuid, origin: &str, name: &str) -> Told<Own> {
        if let Some(own) = keep.get(OWN).await? {
            return Ok(serde_json::from_str(&own).map_err(anyhow::Error::from)?);
        }
        let named = format!("{}-team-{team}", self.install);
        // The start of the sign-in page's own host name. Random, so nobody else can have taken it.
        let (domain, begun) = match keep.get(BEGUN).await? {
            Some(domain) => (domain, true),
            None => {
                let domain = format!("{}-{:016x}", self.install, rand::random::<u64>());
                keep.put(BEGUN, &domain, false).await?;
                (domain, false)
            }
        };
        let there = if begun { self.find(&named).await? } else { None };
        let pool = match there {
            Some(pool) => pool,
            None => self.make(&named, team, origin, name).await?,
        };
        self.dress(&pool).await?;
        self.domain(&pool, &domain).await?;
        let client_id = self.client_of(&pool, origin).await?;
        self.look(&pool, &client_id).await?;

        let page = format!("https://{domain}.auth.{}.amazoncognito.com", self.region);
        let issuer = format!("https://cognito-idp.{}.amazonaws.com/{pool}", self.region);
        let back: String = url::form_urlencoded::byte_serialize(format!("{origin}/sign-in").as_bytes()).collect();
        let own = Own {
            kept: Kept {
                kind: PASSWORD.into(),
                keys_url: format!("{issuer}/.well-known/jwks.json"),
                issuer,
                client_id: client_id.clone(),
                authorize_url: format!("{page}/oauth2/authorize"),
                token_url: format!("{page}/oauth2/token"),
                person_url: None,
                in_form: false,
                secret: None,
            },
            page: PasswordPage {
                authorize_url: format!("{page}/oauth2/authorize"),
                sign_out_url: format!("{page}/logout?client_id={client_id}&logout_uri={back}"),
                add_passkey_url: format!("{page}/passkeys/add?client_id={client_id}&redirect_uri={back}"),
                client_id,
            },
            pool,
        };
        keep.put(OWN, &serde_json::to_string(&own).map_err(anyhow::Error::from)?, true).await?;
        Ok(own)
    }

    /// Removes the pool of a team with everybody in it. Can be done again after it was cut off.
    pub(crate) async fn close(&self, keep: &Keep, team: Uuid) -> Told<()> {
        let own: Option<Own> = keep.get(OWN).await?.map(|o| serde_json::from_str(&o)).transpose().map_err(anyhow::Error::from)?;
        let Some(domain) = keep.get(BEGUN).await? else { return Ok(()) };
        let pool = match own {
            Some(own) => Some(own.pool),
            None => self.find(&format!("{}-team-{team}", self.install)).await?,
        };
        let Some(pool) = pool else { return Ok(()) };
        let there = self.client.describe_user_pool_domain().domain(&domain).send().await.map_err(failed("page"))?;
        if there.domain_description.and_then(|d| d.user_pool_id).is_some_and(|p| p == pool) {
            self.client.delete_user_pool_domain().domain(&domain).user_pool_id(&pool).send().await.map_err(failed("page"))?;
        }
        match self.client.delete_user_pool().user_pool_id(&pool).send().await {
            Err(e) if e.code() == Some("ResourceNotFoundException") => Ok(()),
            other => other.map(|_| ()).map_err(failed("pool")),
        }
    }

    /// The pool made by somebody who was cut off before writing its id down.
    async fn find(&self, named: &str) -> Told<Option<String>> {
        let mut next = None;
        loop {
            let page = self.client.list_user_pools().max_results(60).set_next_token(next).send().await.map_err(failed("list"))?;
            if let Some(pool) = page.user_pools().iter().find(|p| p.name() == Some(named)) {
                return Ok(pool.id().map(Into::into));
            }
            next = page.next_token;
            if next.is_none() {
                return Ok(None);
            }
        }
    }

    async fn make(&self, named: &str, team: Uuid, origin: &str, name: &str) -> Told<String> {
        let invite = MessageTemplateType::builder().email_subject(format!("Your sign in for {name}")).email_message(format!(
            "<p>{} runs on Harbor, at <a href=\"{origin}\">{origin}</a>.</p><p>Sign in as {{username}} with this first password: {{####}}</p>\
             <p>It works for seven days. You then choose your own password and set up an authenticator app.</p>",
            plain(name)
        ));
        let password = PasswordPolicyType::builder()
            .minimum_length(12)
            .require_lowercase(false)
            .require_uppercase(false)
            .require_numbers(false)
            .require_symbols(false)
            .temporary_password_validity_days(7);
        let first = SignInPolicyType::builder().allowed_first_auth_factors(AuthFactorType::Password).allowed_first_auth_factors(AuthFactorType::WebAuthn);
        let recovery = built(RecoveryOptionType::builder().name(RecoveryOptionNameType::VerifiedEmail).priority(1).build())?;
        let email = EmailConfigurationType::builder().email_sending_account(EmailSendingAccountType::Developer).from(&self.from).source_arn(&self.from_arn);
        let made = self
            .client
            .create_user_pool()
            .pool_name(named)
            .username_attributes(UsernameAttributeType::Email)
            .auto_verified_attributes(VerifiedAttributeType::Email)
            // Passkeys need this plan.
            .user_pool_tier(UserPoolTierType::Essentials)
            .admin_create_user_config(AdminCreateUserConfigType::builder().allow_admin_create_user_only(true).invite_message_template(invite.build()).build())
            .policies(UserPoolPolicyType::builder().password_policy(password.build()).sign_in_policy(first.build()).build())
            .account_recovery_setting(AccountRecoverySettingType::builder().recovery_mechanisms(recovery).build())
            .email_configuration(email.build())
            .set_user_pool_tags(Some(HashMap::from([("harbor:install".to_string(), self.install.clone()), ("harbor:team".to_string(), team.to_string())])))
            .send()
            .await
            .map_err(failed("pool"))?;
        made.user_pool.and_then(|p| p.id).ok_or_else(|| anyhow::anyhow!("AWS made a pool without an id").into())
    }

    /// The second step, for everybody.
    async fn dress(&self, pool: &str) -> Told<()> {
        // A passkey checks the person and the device in one go, so it counts as both steps.
        let passkeys = WebAuthnConfigurationType::builder()
            .user_verification(UserVerificationType::Required)
            .factor_configuration(WebAuthnFactorConfigurationType::MultiFactorWithUserVerification);
        self.client
            .set_user_pool_mfa_config()
            .user_pool_id(pool)
            .software_token_mfa_configuration(SoftwareTokenMfaConfigType::builder().enabled(true).build())
            .web_authn_configuration(passkeys.build())
            .mfa_configuration(UserPoolMfaType::On)
            .send()
            .await
            .map(|_| ())
            .map_err(failed("second step"))
    }

    async fn domain(&self, pool: &str, domain: &str) -> Told<()> {
        let there = self.client.describe_user_pool_domain().domain(domain).send().await.map_err(failed("page"))?;
        match there.domain_description.and_then(|d| d.user_pool_id) {
            Some(owner) if owner == pool => return Ok(()),
            Some(_) => return Err(trouble(TroubleKind::Setup, "The name of the sign-in page belongs to another pool.")),
            None => {}
        }
        self.client.create_user_pool_domain().user_pool_id(pool).domain(domain).managed_login_version(2).send().await.map(|_| ()).map_err(failed("page"))
    }

    async fn client_of(&self, pool: &str, origin: &str) -> Told<String> {
        let there = self.client.list_user_pool_clients().user_pool_id(pool).max_results(10).send().await.map_err(failed("program"))?;
        if let Some(id) = there.user_pool_clients().iter().find(|c| c.client_name() == Some(CLIENT)).and_then(|c| c.client_id()) {
            return Ok(id.into());
        }
        let back = format!("{origin}/sign-in");
        let last = TokenValidityUnitsType::builder().id_token(TimeUnitsType::Minutes).access_token(TimeUnitsType::Minutes).refresh_token(TimeUnitsType::Hours);
        let made = self
            .client
            .create_user_pool_client()
            .user_pool_id(pool)
            .client_name(CLIENT)
            .generate_secret(false)
            .supported_identity_providers("COGNITO")
            .prevent_user_existence_errors(PreventUserExistenceErrorTypes::Enabled)
            .explicit_auth_flows(ExplicitAuthFlowsType::AllowUserAuth)
            .explicit_auth_flows(ExplicitAuthFlowsType::AllowUserSrpAuth)
            .explicit_auth_flows(ExplicitAuthFlowsType::AllowRefreshTokenAuth)
            .allowed_o_auth_flows_user_pool_client(true)
            .allowed_o_auth_flows(OAuthFlowType::Code)
            .set_allowed_o_auth_scopes(Some(["openid", "email", "profile"].map(Into::into).to_vec()))
            .callback_urls(&back)
            .logout_urls(&back)
            .id_token_validity(5)
            .access_token_validity(5)
            .refresh_token_validity(13)
            .token_validity_units(last.build())
            .send()
            .await
            .map_err(failed("program"))?;
        made.user_pool_client.and_then(|c| c.client_id).ok_or_else(|| anyhow::anyhow!("AWS made a client without an id").into())
    }

    async fn look(&self, pool: &str, client: &str) -> Told<()> {
        match self.client.create_managed_login_branding().user_pool_id(pool).client_id(client).use_cognito_provided_values(true).send().await {
            Err(e) if e.code() == Some("ManagedLoginBrandingExistsException") => Ok(()),
            other => other.map(|_| ()).map_err(failed("look")),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_name_cannot_write_its_own_invitation() {
        assert_eq!(super::plain("Tide & <b>{####}</b>"), "Tide &amp; &lt;b&gt;####&lt;/b&gt;");
    }
}

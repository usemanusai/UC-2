"""Composed CSS selector corpus for the heuristic login-field tier.

The corpus used to be a hand-maintained literal list. It is now composed from
vocabularies so coverage can grow without the module becoming unreadable: every
family below is a convention that real sign-in pages actually ship — HTML
autofill tokens, test-id attributes, component-library class names, identity
provider markup, localised placeholder copy, and the structural fallbacks that
catch everything else.

Ordering contract
-----------------
Families are emitted from most to least stable: explicit ids, names, autofill
tokens, input types, test-id attributes, ARIA labels, placeholder copy,
id/name fragments, class and framework hooks, then structural fallbacks. The
first selector that resolves on a page wins, so a new family must be inserted
at the position that matches its stability rather than appended blindly.

Every entry is case-insensitively unique and valid CSS. This module is the
single source of truth for both engines: ``rust/tools/generate_heuristics.py``
renders the Rust table from it, and ``engine/kernel/heuristics.py`` re-exports
the result as ``_HEURISTIC_SELECTORS``.

Browser probe
-------------
``build_probe_script`` and ``probe_frames`` are the browser-side half of the
tier. A corpus this size cannot be walked one Selenium round trip at a time, so
the probe evaluates the whole ordered list inside the page (including open
shadow roots) and returns the first usable match. ``probe_frames`` keeps the
corpus order authoritative across frames: the winning selector is the earliest
entry that resolves anywhere, not merely the first entry that resolves in the
top document.
"""
from __future__ import annotations

import json
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

FIELD_KINDS = ("email", "password", "submit", "next")

# ── Test-id attribute conventions ───────────────────────────────────────────
# The primary set is what testing-library, Cypress, Playwright, and the major
# component libraries document; the secondary set covers the long tail of
# in-house conventions seen in enterprise markup.
_PRIMARY_TEST_ATTRIBUTES = (
    "data-testid",
    "data-test-id",
    "data-test",
    "data-cy",
    "data-qa",
    "data-qa-id",
    "data-e2e",
    "data-tid",
    "data-automation-id",
    "data-selenium",
    "data-pw",
    "data-hook",
)

_SECONDARY_TEST_ATTRIBUTES = (
    "data-testselector",
    "data-cypress",
    "data-e2e-id",
    "data-automationid",
    "data-automation",
    "data-selenium-id",
    "data-pw-id",
    "data-playwright",
    "data-testing",
    "data-auid",
    "data-analytics-id",
    "data-tracking-id",
    "data-component-id",
    "data-element-id",
    "data-field",
    "data-name",
    "data-id",
    "data-role",
    "data-purpose",
    "data-identifier",
    "data-input",
    "data-form-field",
    "data-bind",
    "data-bind-key",
    "data-validate",
    "data-ref",
    "data-target",
    "data-type",
    "data-kind",
    "data-slot",
)

# ── Semantic values carried by the test-id attributes ───────────────────────
_EMAIL_TEST_VALUES = (
    "email",
    "username",
    "user",
    "login",
    "login-email",
    "login-username",
    "email-input",
    "username-input",
    "login-input",
    "signin-email",
    "signin-username",
    "sign-in-email",
    "sign-in-username",
    "auth-email",
    "auth-username",
    "identifier",
    "user-id",
    "userId",
    "account",
    "account-email",
    "login-id",
    "loginId",
    "user_email",
    "user-email",
    "input-email",
    "input-username",
    "form-email",
    "form-username",
    "email-field",
    "username-field",
    "email-address",
    "emailAddress",
    "userName",
    "user-name",
    "loginName",
    "login-name",
    "accountName",
    "account-name",
    "identifier-input",
    "identifier-field",
    "email-or-username",
    "username-or-email",
    "emailOrUsername",
    "usernameOrEmail",
    "phone",
    "phone-input",
    "mobile",
    "mobile-input",
    "tel",
    "tel-input",
    "phone-number",
    "phoneNumber",
    "msisdn",
    "sso-username",
    "saml-username",
    "idp-username",
    "passkey-username",
    "webauthn-username",
)

_PASSWORD_TEST_VALUES = (
    "password",
    "passwd",
    "pass",
    "pwd",
    "password-input",
    "login-password",
    "signin-password",
    "sign-in-password",
    "auth-password",
    "user-password",
    "current-password",
    "password-field",
    "passwordInput",
    "loginPassword",
    "signinPassword",
    "user_password",
    "user-password",
    "input-password",
    "form-password",
    "password-box",
    "passcode",
    "secret",
    "password-confirm",
    "new-password",
    "password1",
    "password2",
)

_SUBMIT_TEST_VALUES = (
    "submit",
    "login",
    "login-button",
    "login-submit",
    "signin",
    "signin-button",
    "signin-submit",
    "sign-in",
    "sign-in-button",
    "sign-in-submit",
    "auth-submit",
    "auth-button",
    "submit-button",
    "submit-btn",
    "login-btn",
    "signin-btn",
    "continue",
    "next",
    "log-in",
    "log-in-button",
    "log-in-submit",
    "button-submit",
    "form-submit",
    "submitBtn",
    "loginButton",
    "signinButton",
    "submitButton",
    "primary-button",
    "cta-button",
    "action-button",
    "passkey-button",
    "passkey-login",
    "webauthn-button",
    "sso-button",
    "oauth-button",
    "google-login",
    "github-login",
    "microsoft-login",
    "apple-login",
    "saml-login",
)

_NEXT_TEST_VALUES = (
    "next",
    "next-button",
    "next-btn",
    "continue",
    "continue-button",
    "continue-btn",
    "proceed",
    "step-next",
    "next-step",
    "forward",
    "wizard-next",
    "onboarding-next",
)

# ── Curated ids ─────────────────────────────────────────────────────────────
# Real markup from identity providers, CMS platforms, and enterprise suites.
# These lead every field list because they are the highest-confidence entries.
_EMAIL_IDS = (
    "login", "logon", "signin", "sign_in", "sign-in", "signIn",
    "email", "mail", "e_mail", "e-mail", "emailaddress", "email_address",
    "email-address", "emailAddress", "emailInput", "email_input", "email-input",
    "emailField", "email_field", "email-field", "emailBox", "email_box",
    "email-box", "emailText", "email_text", "email-text", "emailControl",
    "email_control", "email-control", "emailElement", "email_element",
    "email-element", "emailEntry", "email_entry", "email-entry", "emailValue",
    "email_value", "email-value", "emailName", "email_name", "email-name",
    "emailId", "email_id", "email-id", "emailAccount", "email_account",
    "email-account", "emailForm", "email_form", "email-form", "emailLogin",
    "email_login", "email-login", "emailUsername", "email_username",
    "email-username",
    "username", "user_name", "user-name", "userName", "usernameInput",
    "username_input", "username-input", "usernameField", "username_field",
    "username-field", "usernameBox", "username_box", "username-box",
    "usernameText", "username_text", "username-text", "usernameControl",
    "username_control", "username-control", "usernameElement",
    "username_element", "username-element", "usernameEntry", "username_entry",
    "username-entry", "usernameValue", "username_value", "username-value",
    "usernameName", "username_name", "username-name", "usernameId",
    "username_id", "username-id", "usernameAccount", "username_account",
    "username-account", "usernameForm", "username_form", "username-form",
    "usernameLogin", "username_login", "username-login", "usernameEmail",
    "username_email", "username-email",
    "user", "userid", "user_id", "user-id", "userId", "userID", "userInput",
    "user_input", "user-input", "userField", "user_field", "user-field",
    "userBox", "user_box", "user-box", "userText", "user_text", "user-text",
    "userControl", "user_control", "user-control", "userElement",
    "user_element", "user-element", "userEntry", "user_entry", "user-entry",
    "userValue", "user_value", "user-value", "userAccount", "user_account",
    "user-account", "userLogin", "user_login", "user-login", "userEmail",
    "user_email", "user-email", "userIdentifier", "user_identifier",
    "user-identifier", "userPrincipal", "user_principal", "user-principal",
    "loginid", "login_id", "login-id", "loginId", "loginID", "loginInput",
    "login_input", "login-input", "loginField", "login_field", "login-field",
    "loginBox", "login_box", "login-box", "loginText", "login_text",
    "login-text", "loginControl", "login_control", "login-control",
    "loginElement", "login_element", "login-element", "loginEntry",
    "login_entry", "login-entry", "loginValue", "login_value", "login-value",
    "loginName", "login_name", "login-name", "loginAccount", "login_account",
    "login-account", "loginEmail", "login_email", "login-email",
    "loginUsername", "login_username", "login-username", "loginUser",
    "login_user", "login-user", "loginIdentifier", "login_identifier",
    "login-identifier", "loginFormEmail", "login-form-email",
    "login_form_email", "loginFormUsername", "login-form-username",
    "login_form_username", "loginFormInput", "login-form-input",
    "login_form_input", "loginFormField", "login-form-field",
    "login_form_field", "login-form", "loginForm", "login_form",
    "account", "accountid", "account_id", "account-id", "accountId",
    "accountName", "account_name", "account-name", "accountInput",
    "account_input", "account-input", "accountField", "account_field",
    "account-field", "accountEmail", "account_email", "account-email",
    "accountIdentifier", "account_identifier", "account-identifier",
    "accountLogin", "account_login", "account-login", "accountUser",
    "account_user", "account-user", "accountBox", "account_box",
    "account-box", "accountText", "account_text", "account-text",
    "accountValue", "account_value", "account-value", "accountForm",
    "account_form", "account-form", "accountEntry", "account_entry",
    "account-entry", "accountElement", "account_element", "account-element",
    "accountControl", "account_control", "account-control",
    "identifier", "identifierId", "identifier_id", "identifier-id",
    "identifierInput", "identifier_input", "identifier-input",
    "identifierField", "identifier_field", "identifier-field",
    "identifierBox", "identifier_box", "identifier-box", "identifierText",
    "identifier_text", "identifier-text", "identifierValue",
    "identifier_value", "identifier-value", "identifierName",
    "identifier_name", "identifier-name", "identifierForm",
    "identifier_form", "identifier-form", "identifierEntry",
    "identifier_entry", "identifier-entry", "identifierElement",
    "identifier_element", "identifier-element", "identifierControl",
    "identifier_control", "identifier-control",
    "identity", "identityInput", "identity_input", "identity-input",
    "identityField", "identity_field", "identity-field", "identityValue",
    "identity_value", "identity-value", "identityName", "identity_name",
    "identity-name", "principal", "principalInput", "principal_input",
    "principal-input", "upn", "upnInput", "upn_input", "upn-input",
    "credential", "credential_0", "credentialInput", "credential_input",
    "credential-input",
    "phone", "phoneInput", "phone_input", "phone-input", "phoneField",
    "phone_field", "phone-field", "phoneNumber", "phone_number",
    "phone-number", "phoneNumberInput", "phone_number_input",
    "phone-number-input", "mobile", "mobileInput", "mobile_input",
    "mobile-input", "mobileNumber", "mobile_number", "mobile-number",
    "mobileNumberInput", "mobile_number_input", "mobile-number-input",
    "tel", "telInput", "tel_input", "tel-input", "telNumber", "tel_number",
    "tel-number", "telephone", "telephoneInput", "telephone_input",
    "telephone-input", "msisdn", "msisdnInput", "msisdn_input",
    "msisdn-input", "phone_email", "phoneEmail", "phone-email",
    "email_phone", "emailPhone", "email-phone", "contact", "contactInput",
    "contact_input", "contact-input", "contactEmail", "contact_email",
    "contact-email", "contactNumber", "contact_number", "contact-number",
    "uname", "uid", "usr", "un", "nick", "nickname", "handle", "screenname",
    "screen_name", "screen-name", "alias", "member", "memberid", "member_id",
    "member-id", "memberId", "memberName", "member_name", "member-name",
    "memberEmail", "member_email", "member-email", "mb_id", "mbId", "mb-id",
    "j_username", "jUsername", "j-username", "session_key", "sessionKey",
    "session-key", "loginfmt", "login_fmt", "login-fmt", "i0116",
    "i0116_input", "idToken1", "id_token_1", "idtoken1", "login_field",
    "login-field", "user_login", "user-login", "txtUserName", "txtUsername",
    "txtEmail", "txt_username", "txt_email", "txtUser", "txt_user",
    "txtLogin", "txt_login", "tbUserName", "tbUsername", "tbEmail",
    "tbLogin", "tbUser", "tb_user", "tb_email", "tb_login", "uxUsername",
    "uxEmail", "uxLogin", "ux_user", "ux_email", "ux_login",
    "inputEmail", "input_email", "input-email", "inputUsername",
    "input_username", "input-username", "inputLogin", "input_login",
    "input-login", "inputUser", "input_user", "input-user", "inputAccount",
    "input_account", "input-account", "inputIdentifier", "input_identifier",
    "input-identifier", "formEmail", "form_email", "form-email",
    "formUsername", "form_username", "form-username", "formLogin",
    "form_login", "form-login", "formUser", "form_user", "form-user",
    "okta-signin-username", "okta_signin_username", "oktaSigninUsername",
    "okta-username", "oktaUsername", "okta-email", "oktaEmail",
    "okta-identifier", "oktaIdentifier", "auth0-username", "auth0Username",
    "auth0-email", "auth0Email", "auth0-identifier", "auth0Identifier",
    "clerk-email", "clerkEmail", "clerk-identifier", "clerkIdentifier",
    "clerk-email-input", "clerk-identifier-input", "supabase-email",
    "supabaseEmail", "supabase-email-input", "firebase-email",
    "firebaseEmail", "firebaseui-input-email", "firebaseui-email",
    "firebaseui-email-input", "firebaseui-input", "keycloak-username",
    "keycloakUsername", "keycloak-email", "keycloakEmail", "entra-username",
    "entraUsername", "entra-email", "entraEmail", "azure-username",
    "azureUsername", "azure-email", "azureEmail", "adfs-username",
    "adfsUsername", "adfs-email", "adfsEmail", "ping-username",
    "pingUsername", "ping-email", "pingEmail", "onelogin-username",
    "oneloginUsername", "onelogin-email", "oneloginEmail",
    "jumpcloud-username", "jumpcloudUsername", "jumpcloud-email",
    "jumpcloudEmail", "sso-username", "ssoUsername", "sso-email",
    "ssoEmail", "saml-username", "samlUsername", "saml-email", "samlEmail",
    "oidc-username", "oidcUsername", "oidc-email", "oidcEmail",
    "oauth-username", "oauthUsername", "oauth-email", "oauthEmail",
    "webauthn-username", "webauthnUsername", "passkey-username",
    "passkeyUsername", "idp-username", "idpUsername", "idp-email",
    "idpEmail", "idp-discovery-username", "idpDiscoveryUsername",
    "idp-discovery-user", "idpDiscoveryUser",
    "signin-form-username", "signin-form-email", "signin-form-input",
    "signin-form-field", "signin-form-email-input",
    "signin-form-username-input", "auth-form-username", "auth-form-email",
    "auth-form-input", "auth-form-field", "auth-form-email-input",
    "auth-form-username-input", "login-form-email-input",
    "login-form-username-input", "login-form-box", "login-form-text",
    "login-form-control", "login-form-element", "login-form-entry",
    "login-form-value", "login-form-name", "login-form-id",
    "login-form-account", "login-form-user", "login-form-login",
    "login-form-identifier", "login-form-identity", "login-form-principal",
    "login-form-upn", "login-form-credential", "login-form-phone",
    "login-form-mobile", "login-form-tel", "login-form-contact",
    "login-form-member", "login-form-session", "login-form-login-field",
    "login-form-user-field", "login-form-email-field",
    "login-form-username-field",
)

_PASSWORD_IDS = (
    "password", "pass", "passwd", "pwd", "passcode", "passphrase",
    "pass_phrase", "pass-phrase", "secret", "passwordInput", "password_input",
    "password-input", "passwordField", "password_field", "password-field",
    "passwordBox", "password_box", "password-box", "passwordText",
    "password_text", "password-text", "passwordControl", "password_control",
    "password-control", "passwordElement", "password_element",
    "password-element", "passwordEntry", "password_entry", "password-entry",
    "passwordValue", "password_value", "password-value", "passwordName",
    "password_name", "password-name", "passwordId", "password_id",
    "password-id", "passwordForm", "password_form", "password-form",
    "passwordLogin", "password_login", "password-login", "passwordUser",
    "password_user", "password-user", "passwordAccount",
    "password_account", "password-account", "passwordCredential",
    "password_credential", "password-credential", "passwordSecret",
    "password_secret", "password-secret", "passwordKey", "password_key",
    "password-key", "passwordInputField", "password_input_field",
    "password-input-field", "passwordInputBox", "password_input_box",
    "password-input-box", "passwordInputText", "password_input_text",
    "password-input-text", "passwordInputControl", "password_input_control",
    "password-input-control", "passwordInputElement",
    "password_input_element", "password-input-element", "passwordInputEntry",
    "password_input_entry", "password-input-entry", "passwordInputValue",
    "password_input_value", "password-input-value", "passwordInputName",
    "password_input_name", "password-input-name", "passwordInputId",
    "password_input_id", "password-input-id", "passwordInputForm",
    "password_input_form", "password-input-form", "passwordInputLogin",
    "password_input_login", "password-input-login", "passwordInputUser",
    "password_input_user", "password-input-user", "passwordInputAccount",
    "password_input_account", "password-input-account",
    "passwordInputCredential", "password_input_credential",
    "password-input-credential", "passwordInputSecret",
    "password_input_secret", "password-input-secret", "passwordInputKey",
    "password_input_key", "password-input-key",
    "login-password", "login_password", "loginPassword",
    "login-password-input", "login_password_input", "loginPasswordInput",
    "login-password-field", "login_password_field", "loginPasswordField",
    "login-password-box", "login_password_box", "loginPasswordBox",
    "login-password-text", "login_password_text", "loginPasswordText",
    "login-password-control", "login_password_control",
    "loginPasswordControl", "login-password-element",
    "login_password_element", "loginPasswordElement", "login-password-entry",
    "login_password_entry", "loginPasswordEntry", "login-password-value",
    "login_password_value", "loginPasswordValue", "login-password-name",
    "login_password_name", "loginPasswordName", "login-password-id",
    "login_password_id", "loginPasswordId", "login-password-form",
    "login_password_form", "loginPasswordForm", "login-password-login",
    "login_password_login", "loginPasswordLogin", "login-password-user",
    "login_password_user", "loginPasswordUser", "login-password-account",
    "login_password_account", "loginPasswordAccount",
    "login-password-credential", "login_password_credential",
    "loginPasswordCredential", "login-password-secret",
    "login_password_secret", "loginPasswordSecret", "login-password-key",
    "login_password_key", "loginPasswordKey",
    "signin-password", "signin_password", "signinPassword",
    "signin-password-input", "signin_password_input", "signinPasswordInput",
    "signin-password-field", "signin_password_field", "signinPasswordField",
    "signin-password-box", "signin_password_box", "signinPasswordBox",
    "signin-password-text", "signin_password_text", "signinPasswordText",
    "signin-password-control", "signin_password_control",
    "signinPasswordControl", "signin-password-element",
    "signin_password_element", "signinPasswordElement",
    "signin-password-entry", "signin_password_entry", "signinPasswordEntry",
    "signin-password-value", "signin_password_value", "signinPasswordValue",
    "signin-password-name", "signin_password_name", "signinPasswordName",
    "signin-password-id", "signin_password_id", "signinPasswordId",
    "signin-password-form", "signin_password_form", "signinPasswordForm",
    "signin-password-login", "signin_password_login", "signinPasswordLogin",
    "signin-password-user", "signin_password_user", "signinPasswordUser",
    "signin-password-account", "signin_password_account",
    "signinPasswordAccount", "signin-password-credential",
    "signin_password_credential", "signinPasswordCredential",
    "signin-password-secret", "signin_password_secret",
    "signinPasswordSecret", "signin-password-key", "signin_password_key",
    "signinPasswordKey",
    "auth-password", "auth_password", "authPassword", "auth-password-input",
    "auth_password_input", "authPasswordInput", "auth-password-field",
    "auth_password_field", "authPasswordField", "auth-password-box",
    "auth_password_box", "authPasswordBox", "auth-password-text",
    "auth_password_text", "authPasswordText", "auth-password-control",
    "auth_password_control", "authPasswordControl", "auth-password-element",
    "auth_password_element", "authPasswordElement", "auth-password-entry",
    "auth_password_entry", "authPasswordEntry", "auth-password-value",
    "auth_password_value", "authPasswordValue", "auth-password-name",
    "auth_password_name", "authPasswordName", "auth-password-id",
    "auth_password_id", "authPasswordId", "auth-password-form",
    "auth_password_form", "authPasswordForm", "auth-password-login",
    "auth_password_login", "authPasswordLogin", "auth-password-user",
    "auth_password_user", "authPasswordUser", "auth-password-account",
    "auth_password_account", "authPasswordAccount",
    "auth-password-credential", "auth_password_credential",
    "authPasswordCredential", "auth-password-secret",
    "auth_password_secret", "authPasswordSecret", "auth-password-key",
    "auth_password_key", "authPasswordKey",
    "user-password", "user_password", "userPassword", "user-password-input",
    "user_password_input", "userPasswordInput", "user-password-field",
    "user_password_field", "userPasswordField", "user-password-box",
    "user_password_box", "userPasswordBox", "user-password-text",
    "user_password_text", "userPasswordText", "user-password-control",
    "user_password_control", "userPasswordControl", "user-password-element",
    "user_password_element", "userPasswordElement", "user-password-entry",
    "user_password_entry", "userPasswordEntry", "user-password-value",
    "user_password_value", "userPasswordValue", "user-password-name",
    "user_password_name", "userPasswordName", "user-password-id",
    "user_password_id", "userPasswordId", "user-password-form",
    "user_password_form", "userPasswordForm", "user-password-login",
    "user_password_login", "userPasswordLogin", "user-password-user",
    "user_password_user", "userPasswordUser", "user-password-account",
    "user_password_account", "userPasswordAccount",
    "user-password-credential", "user_password_credential",
    "userPasswordCredential", "user-password-secret",
    "user_password_secret", "userPasswordSecret", "user-password-key",
    "user_password_key", "userPasswordKey",
    "current-password", "current_password", "currentPassword",
    "current-password-input", "current_password_input",
    "currentPasswordInput", "current-password-field",
    "current_password_field", "currentPasswordField",
    "current-password-box", "current_password_box", "currentPasswordBox",
    "current-password-text", "current_password_text", "currentPasswordText",
    "current-password-control", "current_password_control",
    "currentPasswordControl", "current-password-element",
    "current_password_element", "currentPasswordElement",
    "current-password-entry", "current_password_entry",
    "currentPasswordEntry", "current-password-value",
    "current_password_value", "currentPasswordValue",
    "current-password-name", "current_password_name", "currentPasswordName",
    "current-password-id", "current_password_id", "currentPasswordId",
    "current-password-form", "current_password_form", "currentPasswordForm",
    "current-password-login", "current_password_login",
    "currentPasswordLogin", "current-password-user",
    "current_password_user", "currentPasswordUser",
    "current-password-account", "current_password_account",
    "currentPasswordAccount", "current-password-credential",
    "current_password_credential", "currentPasswordCredential",
    "current-password-secret", "current_password_secret",
    "currentPasswordSecret", "current-password-key",
    "current_password_key", "currentPasswordKey",
    "form-password", "form_password", "formPassword", "form-password-input",
    "form_password_input", "formPasswordInput", "form-password-field",
    "form_password_field", "formPasswordField", "form-password-box",
    "form_password_box", "formPasswordBox", "form-password-text",
    "form_password_text", "formPasswordText", "form-password-control",
    "form_password_control", "formPasswordControl", "form-password-element",
    "form_password_element", "formPasswordElement", "form-password-entry",
    "form_password_entry", "formPasswordEntry", "form-password-value",
    "form_password_value", "formPasswordValue", "form-password-name",
    "form_password_name", "formPasswordName", "form-password-id",
    "form_password_id", "formPasswordId", "form-password-form",
    "form_password_form", "formPasswordForm", "form-password-login",
    "form_password_login", "formPasswordLogin", "form-password-user",
    "form_password_user", "formPasswordUser", "form-password-account",
    "form_password_account", "formPasswordAccount",
    "form-password-credential", "form_password_credential",
    "formPasswordCredential", "form-password-secret",
    "form_password_secret", "formPasswordSecret", "form-password-key",
    "form_password_key", "formPasswordKey",
    "input-password", "input_password", "inputPassword",
    "input-password-input", "input_password_input", "inputPasswordInput",
    "input-password-field", "input_password_field", "inputPasswordField",
    "input-password-box", "input_password_box", "inputPasswordBox",
    "input-password-text", "input_password_text", "inputPasswordText",
    "input-password-control", "input_password_control",
    "inputPasswordControl", "input-password-element",
    "input_password_element", "inputPasswordElement",
    "input-password-entry", "input_password_entry", "inputPasswordEntry",
    "input-password-value", "input_password_value", "inputPasswordValue",
    "input-password-name", "input_password_name", "inputPasswordName",
    "input-password-id", "input_password_id", "inputPasswordId",
    "input-password-form", "input_password_form", "inputPasswordForm",
    "input-password-login", "input_password_login", "inputPasswordLogin",
    "input-password-user", "input_password_user", "inputPasswordUser",
    "input-password-account", "input_password_account",
    "inputPasswordAccount", "input-password-credential",
    "input_password_credential", "inputPasswordCredential",
    "input-password-secret", "input_password_secret", "inputPasswordSecret",
    "input-password-key", "input_password_key", "inputPasswordKey",
    "txtPassword", "txt_password", "txt_password_input", "txtPasswordInput",
    "tbPassword", "tb_password", "uxPassword", "ux_password",
    "j_password", "jPassword", "j-password", "os_password", "osPassword",
    "os-password", "session_password", "sessionPassword",
    "session-password", "credential_1", "credential1", "credential_1_input",
    "ap_password", "passp-field-passwd", "UserPassword", "member_pw",
    "memberPw", "member-pw", "mb_password", "mbPassword", "mb-password",
    "okta-signin-password", "okta_signin_password", "oktaSigninPassword",
    "okta-password", "oktaPassword", "auth0-password", "auth0Password",
    "clerk-password", "clerkPassword", "clerk-password-field",
    "supabase-password", "supabasePassword", "supabase-password-input",
    "firebase-password", "firebasePassword", "firebaseui-input-password",
    "firebaseui-password", "firebaseui-password-input", "keycloak-password",
    "keycloakPassword", "entra-password", "entraPassword", "azure-password",
    "azurePassword", "adfs-password", "adfsPassword", "ping-password",
    "pingPassword", "onelogin-password", "oneloginPassword",
    "jumpcloud-password", "jumpcloudPassword", "sso-password",
    "ssoPassword", "saml-password", "samlPassword", "oidc-password",
    "oidcPassword", "oauth-password", "oauthPassword", "webauthn-password",
    "webauthnPassword", "passkey-password", "passkeyPassword",
    "idp-password", "idpPassword", "login-form-password",
    "login_form_password", "loginFormPassword", "login-form-password-input",
    "login_form_password_input", "loginFormPasswordInput",
    "login-form-password-field", "login_form_password_field",
    "loginFormPasswordField", "login-form-password-box",
    "login_form_password_box", "loginFormPasswordBox",
    "signin-form-password", "signin_form_password", "signinFormPassword",
    "signin-form-password-input", "signin_form_password_input",
    "signinFormPasswordInput", "signin-form-password-field",
    "signin_form_password_field", "signinFormPasswordField",
    "signin-form-password-box", "signin_form_password_box",
    "signinFormPasswordBox", "auth-form-password", "auth_form_password",
    "authFormPassword", "auth-form-password-input",
    "auth_form_password_input", "authFormPasswordInput",
    "auth-form-password-field", "auth_form_password_field",
    "authFormPasswordField", "auth-form-password-box",
    "auth_form_password_box", "authFormPasswordBox",
)

_SUBMIT_IDS = (
    "login", "login-btn", "login_btn", "loginBtn", "login-button",
    "login_button", "loginButton", "login-submit", "login_submit",
    "loginSubmit", "login-submit-button", "login-submit-btn",
    "login-action", "login-action-button", "login-action-btn",
    "login-form-submit", "login-form-button", "login-form-btn",
    "login-form-action", "login-primary", "login-cta", "login-main",
    "signin", "signin-btn", "signin_btn", "signinBtn", "signin-button",
    "signin_button", "signinButton", "signin-submit", "signin_submit",
    "signinSubmit", "signin-submit-button", "signin-submit-btn",
    "signin-action", "signin-action-button", "signin-action-btn",
    "signin-form-submit", "signin-form-button", "signin-form-btn",
    "signin-form-action", "signin-primary", "signin-cta", "signin-main",
    "sign-in", "sign_in", "signIn", "sign-in-btn", "sign_in_btn",
    "signInBtn", "sign-in-button", "sign_in_button", "signInButton",
    "sign-in-submit", "sign_in_submit", "signInSubmit", "sign-in-action",
    "sign-in-action-button", "sign-in-action-btn", "sign-in-form-submit",
    "sign-in-form-button", "sign-in-form-btn", "sign-in-primary",
    "sign-in-cta", "sign-in-main",
    "submit", "submit-btn", "submit_btn", "submitBtn", "submit-button",
    "submit_button", "submitButton", "submit-action",
    "submit-action-button", "submit-action-btn", "submit-form",
    "submit-primary", "submit-cta", "submit-main",
    "btn-login", "btn_login", "btnLogin", "btn-signin", "btn_signin",
    "btnSignin", "btn-sign-in", "btn_sign_in", "btnSignIn", "btn-submit",
    "btn_submit", "btnSubmit", "btn-auth", "btn_auth", "btnAuth",
    "btn-continue", "btn_continue", "btnContinue", "btn-next", "btn_next",
    "btnNext", "button-login", "button_login", "buttonLogin",
    "button-signin", "button_signin", "buttonSignin", "button-submit",
    "button_submit", "buttonSubmit", "button-auth", "button_auth",
    "buttonAuth", "button-continue", "button_continue", "buttonContinue",
    "button-next", "button_next", "buttonNext",
    "auth-submit", "auth_submit", "authSubmit", "auth-button",
    "auth_button", "authButton", "auth-btn", "auth_btn", "authBtn",
    "auth-action", "auth-action-button", "auth-action-btn",
    "auth-form-submit", "auth-form-button", "auth-form-btn",
    "auth-form-action", "auth-primary", "auth-cta", "auth-main",
    "continue", "continue-btn", "continue_btn", "continueBtn",
    "continue-button", "continue_button", "continueButton",
    "next", "next-btn", "next_btn", "nextBtn", "next-button",
    "next_button", "nextButton", "next-step", "next_step", "nextStep",
    "proceed", "proceed-btn", "proceed_btn", "proceedBtn",
    "proceed-button", "proceed_button", "proceedButton",
    "form-submit", "form_submit", "formSubmit", "form-button",
    "form_button", "formButton", "form-btn", "form_btn", "formBtn",
    "form-action", "form_action", "formAction",
    "action-login", "action_login", "actionLogin", "action-submit",
    "action_submit", "actionSubmit", "action-button", "action_button",
    "actionButton", "action-btn", "action_btn", "actionBtn",
    "primary-button", "primary_button", "primaryButton", "primary-btn",
    "primary_btn", "primaryBtn", "primary-action", "primary_action",
    "primaryAction", "cta-button", "cta_button", "ctaButton", "cta-btn",
    "cta_btn", "ctaBtn", "main-button", "main_button", "mainButton",
    "main-btn", "main_btn", "mainBtn",
    "idSIButton9", "idSIButton", "identifierNext", "passwordNext",
    "kc-login", "okta-signin-submit", "okta-submit", "auth0-submit",
    "clerk-submit", "supabase-submit", "firebaseui-submit",
    "firebaseui-id-submit", "keycloak-submit", "entra-submit",
    "azure-submit", "adfs-submit", "ping-submit", "onelogin-submit",
    "jumpcloud-submit", "sso-submit", "saml-submit", "oidc-submit",
    "oauth-submit", "webauthn-submit", "passkey-submit", "idp-submit",
    "wp-submit", "sgnBt", "signInSubmit", "loginbutton", "signinbutton",
    "submitbutton",
)

_NEXT_IDS = (
    "next", "next-btn", "next_btn", "nextBtn", "next-button",
    "next_button", "nextButton", "next-step", "next_step", "nextStep",
    "next-action", "next_action", "nextAction", "next-input",
    "next_input", "nextInput", "continue", "continue-btn", "continue_btn",
    "continueBtn", "continue-button", "continue_button", "continueButton",
    "continue-step", "continue_action", "continueAction", "proceed",
    "proceed-btn", "proceed_btn", "proceedBtn", "proceed-button",
    "proceed_button", "proceedButton", "proceed-action", "proceed_action",
    "proceedAction", "forward", "forward-btn", "forward_btn",
    "forwardBtn", "forward-button", "forward_button", "forwardButton",
    "forward-action", "forward_action", "forwardAction", "step-next",
    "step_next", "stepNext", "step-next-btn", "step-next-button",
    "step-continue", "step_continue", "stepContinue", "step-forward",
    "step_forward", "stepForward", "wizard-next", "wizard_next",
    "wizardNext", "wizard-continue", "wizard_continue", "wizardContinue",
    "wizard-forward", "wizard_forward", "wizardForward", "flow-next",
    "flow_next", "flowNext", "flow-continue", "flow_continue",
    "flowContinue", "onboarding-next", "onboarding_next",
    "onboardingNext", "onboarding-continue", "onboarding_continue",
    "onboardingContinue", "multi-step-next", "multi_step_next",
    "multiStepNext", "multi-step-continue", "multi_step_continue",
    "multiStepContinue", "identifierNext", "passwordNext", "idSIButton9",
    "kc-login", "okta-submit", "auth0-submit", "login-next", "login_next",
    "loginNext", "login-continue", "login_continue", "loginContinue",
    "signin-next", "signin_next", "signinNext", "signin-continue",
    "signin_continue", "signinContinue", "auth-next", "auth_next",
    "authNext", "auth-continue", "auth_continue", "authContinue",
    "form-next", "form_next", "formNext", "form-continue",
    "form_continue", "formContinue", "btn-next", "btn_next", "btnNext",
    "btn-continue", "btn_continue", "btnContinue", "button-next",
    "button_next", "buttonNext", "button-continue", "button_continue",
    "buttonContinue", "primary-next", "primary_next", "primaryNext",
    "primary-continue", "primary_continue", "primaryContinue",
    "action-next", "action_next", "actionNext", "action-continue",
    "action_continue", "actionContinue", "cta-next", "cta_next",
    "ctaNext", "cta-continue", "cta_continue", "ctaContinue",
    "main-next", "main_next", "mainNext", "main-continue",
    "main_continue", "mainContinue",
)

# ── Systematic id/name variants ─────────────────────────────────────────────
# The most common naming shape is ``<role><separator><part>``; composing the
# two vocabularies covers the separator and casing conventions that a curated
# list cannot enumerate by hand.
_ID_BASES = (
    "login", "signin", "sign-in", "signIn", "email", "username", "user",
    "account", "identifier", "identity", "phone", "mobile", "tel", "auth",
)

_ID_SUFFIXES = (
    "", "-input", "_input", "Input", "-field", "_field", "Field", "-box",
    "_box", "Box", "-text", "_text", "Text", "-control", "_control",
    "Control", "-element", "_element", "Element", "-entry", "_entry",
    "Entry", "-value", "_value", "Value", "-name", "_name", "Name", "-id",
    "_id", "Id",
)

# ── Curated names ───────────────────────────────────────────────────────────
_EMAIL_NAMES = (
    "login", "Login", "logon", "signin", "sign_in", "sign-in", "signIn",
    "email", "Email", "e-mail", "E-mail", "mail", "Mail", "emailaddress",
    "email_address", "email-address", "emailAddress", "emailAddressInput",
    "emailInput", "email_input", "email-input", "emailField", "email_field",
    "email-field", "emailBox", "email_box", "email-box", "emailText",
    "email_text", "email-text", "emailControl", "email_control",
    "email-control", "emailElement", "email_element", "email-element",
    "emailEntry", "email_entry", "email-entry", "emailValue",
    "email_value", "email-value", "emailName", "email_name", "email-name",
    "emailId", "email_id", "email-id", "emailAccount", "email_account",
    "email-account", "emailForm", "email_form", "email-form",
    "emailLogin", "email_login", "email-login", "emailUsername",
    "email_username", "email-username",
    "username", "Username", "user_name", "user-name", "userName",
    "usernameInput", "username_input", "username-input", "usernameField",
    "username_field", "username-field", "usernameBox", "username_box",
    "username-box", "usernameText", "username_text", "username-text",
    "usernameControl", "username_control", "username-control",
    "usernameElement", "username_element", "username-element",
    "usernameEntry", "username_entry", "username-entry", "usernameValue",
    "username_value", "username-value", "usernameName", "username_name",
    "username-name", "usernameId", "username_id", "username-id",
    "usernameAccount", "username_account", "username-account",
    "usernameForm", "username_form", "username-form", "usernameLogin",
    "username_login", "username-login", "usernameEmail",
    "username_email", "username-email",
    "user", "User", "userid", "user_id", "user-id", "userId", "userID",
    "userInput", "user_input", "user-input", "userField", "user_field",
    "user-field", "userBox", "user_box", "user-box", "userText",
    "user_text", "user-text", "userControl", "user_control",
    "user-control", "userElement", "user_element", "user-element",
    "userEntry", "user_entry", "user-entry", "userValue", "user_value",
    "user-value", "userAccount", "user_account", "user-account",
    "userLogin", "user_login", "user-login", "userEmail", "user_email",
    "user-email", "userIdentifier", "user_identifier", "user-identifier",
    "userPrincipal", "user_principal", "user-principal",
    "loginid", "login_id", "login-id", "loginId", "loginID", "loginInput",
    "login_input", "login-input", "loginField", "login_field",
    "login-field", "loginBox", "login_box", "login-box", "loginText",
    "login_text", "login-text", "loginControl", "login_control",
    "login-control", "loginElement", "login_element", "login-element",
    "loginEntry", "login_entry", "login-entry", "loginValue",
    "login_value", "login-value", "loginName", "login_name",
    "login-name", "loginAccount", "login_account", "login-account",
    "loginEmail", "login_email", "login-email", "loginUsername",
    "login_username", "login-username", "loginUser", "login_user",
    "login-user", "loginIdentifier", "login_identifier",
    "login-identifier", "loginFormEmail", "login-form-email",
    "login_form_email", "loginFormUsername", "login-form-username",
    "login_form_username", "loginFormInput", "login-form-input",
    "login_form_input", "loginFormField", "login-form-field",
    "login_form_field",
    "account", "Account", "accountid", "account_id", "account-id",
    "accountId", "accountName", "account_name", "account-name",
    "accountInput", "account_input", "account-input", "accountField",
    "account_field", "account-field", "accountEmail", "account_email",
    "account-email", "accountIdentifier", "account_identifier",
    "account-identifier", "accountLogin", "account_login",
    "account-login", "accountUser", "account_user", "account-user",
    "accountBox", "account_box", "account-box", "accountText",
    "account_text", "account-text", "accountValue", "account_value",
    "account-value", "accountForm", "account_form", "account-form",
    "accountEntry", "account_entry", "account-entry", "accountElement",
    "account_element", "account-element", "accountControl",
    "account_control", "account-control",
    "identifier", "Identifier", "identifierId", "identifier_id",
    "identifier-id", "identifierInput", "identifier_input",
    "identifier-input", "identifierField", "identifier_field",
    "identifier-field", "identifierBox", "identifier_box",
    "identifier-box", "identifierText", "identifier_text",
    "identifier-text", "identifierValue", "identifier_value",
    "identifier-value", "identifierName", "identifier_name",
    "identifier-name", "identifierForm", "identifier_form",
    "identifier-form", "identifierEntry", "identifier_entry",
    "identifier-entry", "identifierElement", "identifier_element",
    "identifier-element", "identifierControl", "identifier_control",
    "identifier-control", "identity", "identityInput", "identity_input",
    "identity-input", "identityField", "identity_field",
    "identity-field", "identityValue", "identity_value",
    "identity-value", "identityName", "identity_name", "identity-name",
    "principal", "principalInput", "principal_input", "principal-input",
    "upn", "UPN", "upnInput", "upn_input", "upn-input", "credential",
    "credential_0", "credentialInput", "credential_input",
    "credential-input",
    "phone", "Phone", "phoneInput", "phone_input", "phone-input",
    "phoneField", "phone_field", "phone-field", "phoneNumber",
    "phone_number", "phone-number", "phoneNumberInput",
    "phone_number_input", "phone-number-input", "mobile", "Mobile",
    "mobileInput", "mobile_input", "mobile-input", "mobileNumber",
    "mobile_number", "mobile-number", "mobileNumberInput",
    "mobile_number_input", "mobile-number-input", "tel", "telInput",
    "tel_input", "tel-input", "telNumber", "tel_number", "tel-number",
    "telephone", "telephoneInput", "telephone_input", "telephone-input",
    "msisdn", "msisdnInput", "msisdn_input", "msisdn-input",
    "phone_email", "phoneEmail", "phone-email", "email_phone",
    "emailPhone", "email-phone", "contact", "contactInput",
    "contact_input", "contact-input", "contactEmail", "contact_email",
    "contact-email", "contactNumber", "contact_number", "contact-number",
    "uname", "uid", "usr", "un", "nick", "nickname", "handle",
    "screenname", "screen_name", "screen-name", "alias", "member",
    "memberid", "member_id", "member-id", "memberId", "memberName",
    "member_name", "member-name", "memberEmail", "member_email",
    "member-email", "mb_id", "mbId", "mb-id", "j_username", "jUsername",
    "j-username", "session_key", "sessionKey", "session-key",
    "loginfmt", "login_fmt", "login-fmt", "i0116", "i0116_input",
    "idToken1", "id_token_1", "idtoken1", "login_field", "login-field",
    "user_login", "user-login", "txtUserName", "txtUsername", "txtEmail",
    "txt_username", "txt_email", "txtUser", "txt_user", "txtLogin",
    "txt_login", "tbUserName", "tbUsername", "tbEmail", "tbLogin",
    "tbUser", "tb_user", "tb_email", "tb_login", "uxUsername", "uxEmail",
    "uxLogin", "ux_user", "ux_email", "ux_login", "inputEmail",
    "input_email", "input-email", "inputUsername", "input_username",
    "input-username", "inputLogin", "input_login", "input-login",
    "inputUser", "input_user", "input-user", "inputAccount",
    "input_account", "input-account", "inputIdentifier",
    "input_identifier", "input-identifier", "formEmail", "form_email",
    "form-email", "formUsername", "form_username", "form-username",
    "formLogin", "form_login", "form-login", "formUser", "form_user",
    "form-user", "LoginForm[username]", "LoginForm[email]",
    "login[username]", "login[email]", "login[user]", "login[login]",
    "user[email]", "user[login]", "user[username]", "user[user]",
    "user[email_address]", "user[login_id]", "user[account]",
    "user[identifier]", "user[phone]", "user[mobile]", "user[tel]",
    "account[email]", "account[username]", "account[login]",
    "account[user]", "account[name]", "account[id]",
    "auth[email]", "auth[username]", "auth[login]", "auth[user]",
    "signin[email]", "signin[username]", "signin[login]",
    "signin[user]", "session[email]", "session[username]",
    "session[username_or_email]", "session[login]", "session[user]",
    "credentials[email]", "credentials[username]",
    "credentials[login]", "credentials[user]", "form[email]",
    "form[username]", "form[login]", "form[user]", "data[email]",
    "data[username]", "data[login]", "data[user]",
    "okta-signin-username", "okta_signin_username",
    "oktaSigninUsername", "okta-username", "oktaUsername",
    "okta-email", "oktaEmail", "okta-identifier", "oktaIdentifier",
    "auth0-username", "auth0Username", "auth0-email", "auth0Email",
    "auth0-identifier", "auth0Identifier", "clerk-email", "clerkEmail",
    "clerk-identifier", "clerkIdentifier", "clerk-email-input",
    "clerk-identifier-input", "supabase-email", "supabaseEmail",
    "supabase-email-input", "firebase-email", "firebaseEmail",
    "firebaseui-input-email", "firebaseui-email",
    "firebaseui-email-input", "firebaseui-input", "keycloak-username",
    "keycloakUsername", "keycloak-email", "keycloakEmail",
    "entra-username", "entraUsername", "entra-email", "entraEmail",
    "azure-username", "azureUsername", "azure-email", "azureEmail",
    "adfs-username", "adfsUsername", "adfs-email", "adfsEmail",
    "ping-username", "pingUsername", "ping-email", "pingEmail",
    "onelogin-username", "oneloginUsername", "onelogin-email",
    "oneloginEmail", "jumpcloud-username", "jumpcloudUsername",
    "jumpcloud-email", "jumpcloudEmail", "sso-username", "ssoUsername",
    "sso-email", "ssoEmail", "saml-username", "samlUsername",
    "saml-email", "samlEmail", "oidc-username", "oidcUsername",
    "oidc-email", "oidcEmail", "oauth-username", "oauthUsername",
    "oauth-email", "oauthEmail", "webauthn-username",
    "webauthnUsername", "passkey-username", "passkeyUsername",
    "idp-username", "idpUsername", "idp-email", "idpEmail",
    "idp-discovery-username", "idpDiscoveryUsername",
    "idp-discovery-user", "idpDiscoveryUser", "signin-form-username",
    "signin-form-email", "signin-form-input", "signin-form-field",
    "signin-form-email-input", "signin-form-username-input",
    "auth-form-username", "auth-form-email", "auth-form-input",
    "auth-form-field", "auth-form-email-input",
    "auth-form-username-input", "login-form-email-input",
    "login-form-username-input",
)

_PASSWORD_NAMES = (
    "password", "Password", "pass", "Pass", "passwd", "Passwd", "pwd",
    "Pwd", "passcode", "passphrase", "pass_phrase", "pass-phrase",
    "secret", "passwordInput", "password_input", "password-input",
    "passwordField", "password_field", "password-field", "passwordBox",
    "password_box", "password-box", "passwordText", "password_text",
    "password-text", "passwordControl", "password_control",
    "password-control", "passwordElement", "password_element",
    "password-element", "passwordEntry", "password_entry",
    "password-entry", "passwordValue", "password_value",
    "password-value", "passwordName", "password_name", "password-name",
    "passwordId", "password_id", "password-id", "passwordForm",
    "password_form", "password-form", "passwordLogin",
    "password_login", "password-login", "passwordUser",
    "password_user", "password-user", "passwordAccount",
    "password_account", "password-account", "passwordCredential",
    "password_credential", "password-credential", "passwordSecret",
    "password_secret", "password-secret", "passwordKey",
    "password_key", "password-key", "passwordInputField",
    "password_input_field", "password-input-field", "passwordInputBox",
    "password_input_box", "password-input-box", "passwordInputText",
    "password_input_text", "password-input-text",
    "passwordInputControl", "password_input_control",
    "password-input-control", "passwordInputElement",
    "password_input_element", "password-input-element",
    "passwordInputEntry", "password_input_entry",
    "password-input-entry", "passwordInputValue",
    "password_input_value", "password-input-value",
    "passwordInputName", "password_input_name", "password-input-name",
    "passwordInputId", "password_input_id", "password-input-id",
    "passwordInputForm", "password_input_form", "password-input-form",
    "passwordInputLogin", "password_input_login",
    "password-input-login", "passwordInputUser",
    "password_input_user", "password-input-user",
    "passwordInputAccount", "password_input_account",
    "password-input-account", "passwordInputCredential",
    "password_input_credential", "password-input-credential",
    "passwordInputSecret", "password_input_secret",
    "password-input-secret", "passwordInputKey", "password_input_key",
    "password-input-key",
    "login-password", "login_password", "loginPassword",
    "login-password-input", "login_password_input", "loginPasswordInput",
    "login-password-field", "login_password_field", "loginPasswordField",
    "login-password-box", "login_password_box", "loginPasswordBox",
    "login-password-text", "login_password_text", "loginPasswordText",
    "login-password-control", "login_password_control",
    "loginPasswordControl", "login-password-element",
    "login_password_element", "loginPasswordElement",
    "login-password-entry", "login_password_entry", "loginPasswordEntry",
    "login-password-value", "login_password_value",
    "loginPasswordValue", "login-password-name",
    "login_password_name", "loginPasswordName", "login-password-id",
    "login_password_id", "loginPasswordId", "login-password-form",
    "login_password_form", "loginPasswordForm", "login-password-login",
    "login_password_login", "loginPasswordLogin", "login-password-user",
    "login_password_user", "loginPasswordUser",
    "login-password-account", "login_password_account",
    "loginPasswordAccount", "login-password-credential",
    "login_password_credential", "loginPasswordCredential",
    "login-password-secret", "login_password_secret",
    "loginPasswordSecret", "login-password-key", "login_password_key",
    "loginPasswordKey",
    "signin-password", "signin_password", "signinPassword",
    "signin-password-input", "signin_password_input",
    "signinPasswordInput", "signin-password-field",
    "signin_password_field", "signinPasswordField",
    "signin-password-box", "signin_password_box", "signinPasswordBox",
    "signin-password-text", "signin_password_text",
    "signinPasswordText", "signin-password-control",
    "signin_password_control", "signinPasswordControl",
    "signin-password-element", "signin_password_element",
    "signinPasswordElement", "signin-password-entry",
    "signin_password_entry", "signinPasswordEntry",
    "signin-password-value", "signin_password_value",
    "signinPasswordValue", "signin-password-name",
    "signin_password_name", "signinPasswordName",
    "signin-password-id", "signin_password_id", "signinPasswordId",
    "signin-password-form", "signin_password_form",
    "signinPasswordForm", "signin-password-login",
    "signin_password_login", "signinPasswordLogin",
    "signin-password-user", "signin_password_user",
    "signinPasswordUser", "signin-password-account",
    "signin_password_account", "signinPasswordAccount",
    "signin-password-credential", "signin_password_credential",
    "signinPasswordCredential", "signin-password-secret",
    "signin_password_secret", "signinPasswordSecret",
    "signin-password-key", "signin_password_key", "signinPasswordKey",
    "auth-password", "auth_password", "authPassword",
    "auth-password-input", "auth_password_input", "authPasswordInput",
    "auth-password-field", "auth_password_field", "authPasswordField",
    "auth-password-box", "auth_password_box", "authPasswordBox",
    "auth-password-text", "auth_password_text", "authPasswordText",
    "auth-password-control", "auth_password_control",
    "authPasswordControl", "auth-password-element",
    "auth_password_element", "authPasswordElement",
    "auth-password-entry", "auth_password_entry", "authPasswordEntry",
    "auth-password-value", "auth_password_value", "authPasswordValue",
    "auth-password-name", "auth_password_name", "authPasswordName",
    "auth-password-id", "auth_password_id", "authPasswordId",
    "auth-password-form", "auth_password_form", "authPasswordForm",
    "auth-password-login", "auth_password_login", "authPasswordLogin",
    "auth-password-user", "auth_password_user", "authPasswordUser",
    "auth-password-account", "auth_password_account",
    "authPasswordAccount", "auth-password-credential",
    "auth_password_credential", "authPasswordCredential",
    "auth-password-secret", "auth_password_secret",
    "authPasswordSecret", "auth-password-key", "auth_password_key",
    "authPasswordKey",
    "user-password", "user_password", "userPassword",
    "user-password-input", "user_password_input", "userPasswordInput",
    "user-password-field", "user_password_field", "userPasswordField",
    "user-password-box", "user_password_box", "userPasswordBox",
    "user-password-text", "user_password_text", "userPasswordText",
    "user-password-control", "user_password_control",
    "userPasswordControl", "user-password-element",
    "user_password_element", "userPasswordElement",
    "user-password-entry", "user_password_entry", "userPasswordEntry",
    "user-password-value", "user_password_value", "userPasswordValue",
    "user-password-name", "user_password_name", "userPasswordName",
    "user-password-id", "user_password_id", "userPasswordId",
    "user-password-form", "user_password_form", "userPasswordForm",
    "user-password-login", "user_password_login", "userPasswordLogin",
    "user-password-user", "user_password_user", "userPasswordUser",
    "user-password-account", "user_password_account",
    "userPasswordAccount", "user-password-credential",
    "user_password_credential", "userPasswordCredential",
    "user-password-secret", "user_password_secret",
    "userPasswordSecret", "user-password-key", "user_password_key",
    "userPasswordKey",
    "current-password", "current_password", "currentPassword",
    "current-password-input", "current_password_input",
    "currentPasswordInput", "current-password-field",
    "current_password_field", "currentPasswordField",
    "current-password-box", "current_password_box", "currentPasswordBox",
    "current-password-text", "current_password_text",
    "currentPasswordText", "current-password-control",
    "current_password_control", "currentPasswordControl",
    "current-password-element", "current_password_element",
    "currentPasswordElement", "current-password-entry",
    "current_password_entry", "currentPasswordEntry",
    "current-password-value", "current_password_value",
    "currentPasswordValue", "current-password-name",
    "current_password_name", "currentPasswordName",
    "current-password-id", "current_password_id", "currentPasswordId",
    "current-password-form", "current_password_form",
    "currentPasswordForm", "current-password-login",
    "current_password_login", "currentPasswordLogin",
    "current-password-user", "current_password_user",
    "currentPasswordUser", "current-password-account",
    "current_password_account", "currentPasswordAccount",
    "current-password-credential", "current_password_credential",
    "currentPasswordCredential", "current-password-secret",
    "current_password_secret", "currentPasswordSecret",
    "current-password-key", "current_password_key", "currentPasswordKey",
    "form-password", "form_password", "formPassword",
    "form-password-input", "form_password_input", "formPasswordInput",
    "form-password-field", "form_password_field", "formPasswordField",
    "form-password-box", "form_password_box", "formPasswordBox",
    "form-password-text", "form_password_text", "formPasswordText",
    "form-password-control", "form_password_control",
    "formPasswordControl", "form-password-element",
    "form_password_element", "formPasswordElement",
    "form-password-entry", "form_password_entry", "formPasswordEntry",
    "form-password-value", "form_password_value", "formPasswordValue",
    "form-password-name", "form_password_name", "formPasswordName",
    "form-password-id", "form_password_id", "formPasswordId",
    "form-password-form", "form_password_form", "formPasswordForm",
    "form-password-login", "form_password_login", "formPasswordLogin",
    "form-password-user", "form_password_user", "formPasswordUser",
    "form-password-account", "form_password_account",
    "formPasswordAccount", "form-password-credential",
    "form_password_credential", "formPasswordCredential",
    "form-password-secret", "form_password_secret",
    "formPasswordSecret", "form-password-key", "form_password_key",
    "formPasswordKey",
    "input-password", "input_password", "inputPassword",
    "input-password-input", "input_password_input", "inputPasswordInput",
    "input-password-field", "input_password_field", "inputPasswordField",
    "input-password-box", "input_password_box", "inputPasswordBox",
    "input-password-text", "input_password_text", "inputPasswordText",
    "input-password-control", "input_password_control",
    "inputPasswordControl", "input-password-element",
    "input_password_element", "inputPasswordElement",
    "input-password-entry", "input_password_entry", "inputPasswordEntry",
    "input-password-value", "input_password_value", "inputPasswordValue",
    "input-password-name", "input_password_name", "inputPasswordName",
    "input-password-id", "input_password_id", "inputPasswordId",
    "input-password-form", "input_password_form", "inputPasswordForm",
    "input-password-login", "input_password_login", "inputPasswordLogin",
    "input-password-user", "input_password_user", "inputPasswordUser",
    "input-password-account", "input_password_account",
    "inputPasswordAccount", "input-password-credential",
    "input_password_credential", "inputPasswordCredential",
    "input-password-secret", "input_password_secret",
    "inputPasswordSecret", "input-password-key", "input_password_key",
    "inputPasswordKey",
    "txtPassword", "txt_password", "txt_password_input",
    "txtPasswordInput", "tbPassword", "tb_password", "uxPassword",
    "ux_password", "j_password", "jPassword", "j-password",
    "os_password", "osPassword", "os-password", "session_password",
    "sessionPassword", "session-password", "credential_1", "credential1",
    "credential_1_input", "ap_password", "passp-field-passwd",
    "UserPassword", "member_pw", "memberPw", "member-pw", "mb_password",
    "mbPassword", "mb-password", "okta-signin-password",
    "okta_signin_password", "oktaSigninPassword", "okta-password",
    "oktaPassword", "auth0-password", "auth0Password", "clerk-password",
    "clerkPassword", "clerk-password-field", "supabase-password",
    "supabasePassword", "supabase-password-input", "firebase-password",
    "firebasePassword", "firebaseui-input-password",
    "firebaseui-password", "firebaseui-password-input",
    "keycloak-password", "keycloakPassword", "entra-password",
    "entraPassword", "azure-password", "azurePassword", "adfs-password",
    "adfsPassword", "ping-password", "pingPassword", "onelogin-password",
    "oneloginPassword", "jumpcloud-password", "jumpcloudPassword",
    "sso-password", "ssoPassword", "saml-password", "samlPassword",
    "oidc-password", "oidcPassword", "oauth-password", "oauthPassword",
    "webauthn-password", "webauthnPassword", "passkey-password",
    "passkeyPassword", "idp-password", "idpPassword",
    "login-form-password", "login_form_password", "loginFormPassword",
    "login-form-password-input", "login_form_password_input",
    "loginFormPasswordInput", "login-form-password-field",
    "login_form_password_field", "loginFormPasswordField",
    "signin-form-password", "signin_form_password", "signinFormPassword",
    "signin-form-password-input", "signin_form_password_input",
    "signinFormPasswordInput", "signin-form-password-field",
    "signin_form_password_field", "signinFormPasswordField",
    "auth-form-password", "auth_form_password", "authFormPassword",
    "auth-form-password-input", "auth_form_password_input",
    "authFormPasswordInput", "auth-form-password-field",
    "auth_form_password_field", "authFormPasswordField",
    "LoginForm[password]", "login[password]", "user[password]",
    "user[passwd]", "user[pwd]", "user[pass]", "user[passcode]",
    "user[secret]", "account[password]", "auth[password]",
    "signin[password]", "session[password]", "credentials[password]",
    "form[password]", "data[password]",
)

_SUBMIT_NAMES = (
    "login", "Login", "logon", "signin", "SignIn", "sign_in", "sign-in",
    "signIn", "submit", "Submit", "commit", "continue", "Continue",
    "next", "Next", "proceed", "Proceed", "forward", "Forward",
    "action", "Action", "wp-submit", "wp_submit", "wpSubmit",
    "login-submit", "login_submit", "loginSubmit", "signin-submit",
    "signin_submit", "signinSubmit", "sign-in-submit", "sign_in_submit",
    "signInSubmit", "submit-login", "submit_login", "submitLogin",
    "submit-signin", "submit_signin", "submitSignin", "submit-button",
    "submit_button", "submitButton", "submit-btn", "submit_btn",
    "submitBtn", "login-button", "login_button", "loginButton",
    "login-btn", "login_btn", "loginBtn", "signin-button",
    "signin_button", "signinButton", "signin-btn", "signin_btn",
    "signinBtn", "sign-in-button", "sign_in_button", "signInButton",
    "sign-in-btn", "sign_in_btn", "signInBtn", "auth-button",
    "auth_button", "authButton", "auth-btn", "auth_btn", "authBtn",
    "auth-submit", "auth_submit", "authSubmit", "continue-button",
    "continue_button", "continueButton", "continue-btn",
    "continue_btn", "continueBtn", "next-button", "next_button",
    "nextButton", "next-btn", "next_btn", "nextBtn", "proceed-button",
    "proceed_button", "proceedButton", "proceed-btn", "proceed_btn",
    "proceedBtn", "forward-button", "forward_button", "forwardButton",
    "forward-btn", "forward_btn", "forwardBtn", "form-submit",
    "form_submit", "formSubmit", "form-button", "form_button",
    "formButton", "form-btn", "form_btn", "formBtn", "form-action",
    "form_action", "formAction", "primary-button", "primary_button",
    "primaryButton", "primary-btn", "primary_btn", "primaryBtn",
    "primary-action", "primary_action", "primaryAction", "cta-button",
    "cta_button", "ctaButton", "cta-btn", "cta_btn", "ctaBtn",
    "main-button", "main_button", "mainButton", "main-btn",
    "main_btn", "mainBtn", "action-button", "action_button",
    "actionButton", "action-btn", "action_btn", "actionBtn",
    "action-login", "action_login", "actionLogin", "action-signin",
    "action_signin", "actionSignin", "action-submit", "action_submit",
    "actionSubmit", "button-login", "button_login", "buttonLogin",
    "button-signin", "button_signin", "buttonSignin",
    "button-submit", "button_submit", "buttonSubmit", "button-auth",
    "button_auth", "buttonAuth", "button-continue",
    "button_continue", "buttonContinue", "button-next",
    "button_next", "buttonNext", "btn-login", "btn_login", "btnLogin",
    "btn-signin", "btn_signin", "btnSignin", "btn-submit",
    "btn_submit", "btnSubmit", "btn-auth", "btn_auth", "btnAuth",
    "btn-continue", "btn_continue", "btnContinue", "btn-next",
    "btn_next", "btnNext", "login-form-submit", "login_form_submit",
    "loginFormSubmit", "login-form-button", "login_form_button",
    "loginFormButton", "login-form-btn", "login_form_btn",
    "loginFormBtn", "signin-form-submit", "signin_form_submit",
    "signinFormSubmit", "signin-form-button", "signin_form_button",
    "signinFormButton", "signin-form-btn", "signin_form_btn",
    "signinFormBtn", "auth-form-submit", "auth_form_submit",
    "authFormSubmit", "auth-form-button", "auth_form_button",
    "authFormButton", "auth-form-btn", "auth_form_btn",
    "authFormBtn", "login-form-action", "login_form_action",
    "loginFormAction", "signin-form-action", "signin_form_action",
    "signinFormAction", "auth-form-action", "auth_form_action",
    "authFormAction", "login-form-continue", "login_form_continue",
    "loginFormContinue", "signin-form-continue",
    "signin_form_continue", "signinFormContinue",
    "auth-form-continue", "auth_form_continue", "authFormContinue",
    "login-form-next", "login_form_next", "loginFormNext",
    "signin-form-next", "signin_form_next", "signinFormNext",
    "auth-form-next", "auth_form_next", "authFormNext",
    "idSIButton9", "idSIButton", "identifierNext", "passwordNext",
    "kc-login", "okta-signin-submit", "oktaSigninSubmit",
    "okta-submit", "oktaSubmit", "auth0-submit", "auth0Submit",
    "clerk-submit", "clerkSubmit", "supabase-submit", "supabaseSubmit",
    "firebaseui-submit", "firebaseui-id-submit", "firebase-submit",
    "keycloak-submit", "keycloakSubmit", "entra-submit",
    "entraSubmit", "azure-submit", "azureSubmit", "adfs-submit",
    "adfsSubmit", "ping-submit", "pingSubmit", "onelogin-submit",
    "oneloginSubmit", "jumpcloud-submit", "jumpcloudSubmit",
    "sso-submit", "ssoSubmit", "saml-submit", "samlSubmit",
    "oidc-submit", "oidcSubmit", "oauth-submit", "oauthSubmit",
    "webauthn-submit", "webauthnSubmit", "passkey-submit",
    "passkeySubmit", "idp-submit", "idpSubmit", "LoginForm[submit]",
    "login[submit]", "user[submit]", "form[submit]", "auth[submit]",
    "signin[submit]", "session[submit]", "credentials[submit]",
    "data[submit]", "login[commit]", "user[commit]", "form[commit]",
    "auth[commit]", "signin[commit]", "session[commit]",
    "credentials[commit]", "data[commit]", "login[action]",
    "user[action]", "form[action]", "auth[action]", "signin[action]",
    "session[action]", "credentials[action]", "data[action]",
)

_NEXT_NAMES = (
    "next", "Next", "continue", "Continue", "proceed", "Proceed",
    "forward", "Forward", "step", "Step", "next-step", "next_step",
    "nextStep", "next-button", "next_button", "nextButton",
    "next-btn", "next_btn", "nextBtn", "continue-button",
    "continue_button", "continueButton", "continue-btn",
    "continue_btn", "continueBtn", "proceed-button",
    "proceed_button", "proceedButton", "proceed-btn", "proceed_btn",
    "proceedBtn", "forward-button", "forward_button", "forwardButton",
    "forward-btn", "forward_btn", "forwardBtn", "step-next",
    "step_next", "stepNext", "step-continue", "step_continue",
    "stepContinue", "step-forward", "step_forward", "stepForward",
    "wizard-next", "wizard_next", "wizardNext", "wizard-continue",
    "wizard_continue", "wizardContinue", "wizard-forward",
    "wizard_forward", "wizardForward", "flow-next", "flow_next",
    "flowNext", "flow-continue", "flow_continue", "flowContinue",
    "onboarding-next", "onboarding_next", "onboardingNext",
    "onboarding-continue", "onboarding_continue",
    "onboardingContinue", "multi-step-next", "multi_step_next",
    "multiStepNext", "multi-step-continue", "multi_step_continue",
    "multiStepContinue", "login-next", "login_next", "loginNext",
    "login-continue", "login_continue", "loginContinue",
    "signin-next", "signin_next", "signinNext", "signin-continue",
    "signin_continue", "signinContinue", "auth-next", "auth_next",
    "authNext", "auth-continue", "auth_continue", "authContinue",
    "form-next", "form_next", "formNext", "form-continue",
    "form_continue", "formContinue", "btn-next", "btn_next",
    "btnNext", "btn-continue", "btn_continue", "btnContinue",
    "button-next", "button_next", "buttonNext", "button-continue",
    "button_continue", "buttonContinue", "primary-next",
    "primary_next", "primaryNext", "primary-continue",
    "primary_continue", "primaryContinue", "action-next",
    "action_next", "actionNext", "action-continue",
    "action_continue", "actionContinue", "cta-next", "cta_next",
    "ctaNext", "cta-continue", "cta_continue", "ctaContinue",
    "main-next", "main_next", "mainNext", "main-continue",
    "main_continue", "mainContinue", "idSIButton9", "identifierNext",
    "passwordNext", "kc-login", "okta-submit", "auth0-submit",
    "login[submit]", "login[continue]", "login[next]", "user[submit]",
    "user[continue]", "user[next]", "form[submit]", "form[continue]",
    "form[next]", "auth[submit]", "auth[continue]", "auth[next]",
    "signin[submit]", "signin[continue]", "signin[next]",
    "session[submit]", "session[continue]", "session[next]",
    "credentials[submit]", "credentials[continue]",
    "credentials[next]", "data[submit]", "data[continue]",
    "data[next]",
)

_NAME_BASES = (
    "login", "signin", "sign-in", "signIn", "email", "username", "user",
    "account", "identifier", "identity", "phone", "mobile", "tel", "auth",
)

_NAME_SUFFIXES = (
    "", "-input", "_input", "Input", "-field", "_field", "Field", "-box",
    "_box", "Box", "-text", "_text", "Text", "-control", "_control",
    "Control", "-element", "_element", "Element", "-entry", "_entry",
    "Entry", "-value", "_value", "Value", "-name", "_name", "Name", "-id",
    "_id", "Id",
)

# ── Autofill tokens ─────────────────────────────────────────────────────────
# https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Attributes/autocomplete
# ``username webauthn`` is the passkey conditional-UI annotation.
_EMAIL_AUTOCOMPLETE = (
    "username", "email", "username webauthn", "email webauthn",
    "username email", "email username", "tel", "tel-national",
    "tel-local", "tel-area-code", "tel-country-code", "tel-extension",
    "phone", "impp", "nickname", "name", "given-name", "additional-name",
    "family-name", "organization", "organization-title", "url",
    "username webauthn email", "email webauthn username",
)

_PASSWORD_AUTOCOMPLETE = (
    "current-password", "password", "current-password webauthn",
    "password webauthn", "new-password", "one-time-code",
)

# ── Localised field vocabulary ──────────────────────────────────────────────
# (identity words, password words) per language. These feed the placeholder and
# ARIA families, which is where non-English sign-in pages are distinguishable.
_LOCALIZED_FIELD_WORDS = (
    (
        ("email", "e-mail", "email address", "username", "user name",
         "user id", "login", "log in", "sign in", "account", "phone",
         "phone number", "mobile", "mobile number", "telephone"),
        ("password", "passcode", "pass phrase", "passphrase"),
    ),
    (
        ("Логин", "Имя пользователя", "Адрес электронной почты", "Почта",
         "Электронная почта", "Телефон", "Мобильный телефон"),
        ("Пароль", "Пароль пользователя"),
    ),
    (
        ("Логін", "Ім я користувача", "Електронна пошта", "Телефон"),
        ("Пароль",),
    ),
    (
        ("Лагін", "Імя карыстальніка", "Электронная пошта"),
        ("Пароль",),
    ),
    (
        ("Потребителско име", "Имейл", "Електронна поща", "Телефон"),
        ("Парола",),
    ),
    (
        ("Корисничко име", "Е-пошта"),
        ("Лозинка",),
    ),
    (
        ("Korisničko ime", "E-pošta", "Email adresa"),
        ("Lozinka",),
    ),
    (
        ("Uporabniško ime", "E-pošta"),
        ("Geslo",),
    ),
    (
        ("Nazwa użytkownika", "Adres e-mail", "E-mail", "Login"),
        ("Hasło",),
    ),
    (
        ("Uživatelské jméno", "E-mail", "Emailová adresa"),
        ("Heslo",),
    ),
    (
        ("Používateľské meno", "E-mail"),
        ("Heslo",),
    ),
    (
        ("Felhasználónév", "E-mail", "Email cím"),
        ("Jelszó",),
    ),
    (
        ("Nume de utilizator", "E-mail", "Adresă de e-mail"),
        ("Parolă",),
    ),
    (
        ("Όνομα χρήστη", "Email", "Διεύθυνση email", "Τηλέφωνο"),
        ("Κωδικός", "Κωδικός πρόσβασης"),
    ),
    (
        ("Kullanıcı adı", "E-posta", "E-posta adresi", "Telefon"),
        ("Şifre", "Parola"),
    ),
    (
        ("İstifadəçi adı", "E-poçt"),
        ("Şifrə",),
    ),
    (
        ("Пайдаланушы аты", "Электрондық пошта"),
        ("Құпия сөз",),
    ),
    (
        ("Foydalanuvchi nomi", "Elektron pochta"),
        ("Parol",),
    ),
    (
        ("Хэрэглэгчийн нэр", "И-мэйл"),
        ("Нууц үг",),
    ),
    (
        ("მომხმარებლის სახელი", "ელფოსტა"),
        ("პაროლი",),
    ),
    (
        ("Օգտանուն", "Էլ. փոստ"),
        ("Գաղտնաբառ",),
    ),
    (
        ("שם משתמש", "דוא ל", "אימייל"),
        ("סיסמה",),
    ),
    (
        ("اسم المستخدم", "البريد الإلكتروني", "البريد", "رقم الهاتف"),
        ("كلمة المرور", "كلمة السر"),
    ),
    (
        ("نام کاربری", "ایمیل", "پست الکترونیک"),
        ("رمز عبور", "گذرواژه"),
    ),
    (
        ("صارف نام", "ای میل"),
        ("پاس ورڈ",),
    ),
    (
        ("उपयोगकर्ता नाम", "ईमेल", "ईमेल पता", "फ़ोन"),
        ("पासवर्ड", "रहस्यशब्द"),
    ),
    (
        ("ব্যবহারকারীর নাম", "ইমেল"),
        ("পাসওয়ার্ড",),
    ),
    (
        ("ਉਪਭੋਗਤਾ ਨਾਮ", "ਈਮੇਲ"),
        ("ਪਾਸਵਰਡ",),
    ),
    (
        ("વપરાશકર્તા નામ", "ઇમેઇલ"),
        ("પાસવર્ડ",),
    ),
    (
        ("वापरकर्तानाव", "ईमेल"),
        ("पासवर्ड",),
    ),
    (
        ("பயனர் பெயர்", "மின்னஞ்சல்"),
        ("கடவுச்சொல்",),
    ),
    (
        ("వినియోగదారు పేరు", "ఇమెయిల్"),
        ("పాస్వర్డ్",),
    ),
    (
        ("ಬಳಕೆದಾರರ ಹೆಸರು", "ಇಮೇಲ್"),
        ("ಪಾಸ್ವರ್ಡ್",),
    ),
    (
        ("ഉപയോക്തൃനാമം", "ഇമെയിൽ"),
        ("പാസ്വേഡ്",),
    ),
    (
        ("පරිශීලක නාමය", "විද්‍යුත් තැපෑල"),
        ("මුරපදය",),
    ),
    (
        ("प्रयोगकर्ता नाम", "इमेल"),
        ("पासवर्ड",),
    ),
    (
        ("ชื่อผู้ใช้", "อีเมล", "อีเมล์", "เบอร์โทร"),
        ("รหัสผ่าน",),
    ),
    (
        ("Tên đăng nhập", "Email", "Địa chỉ email", "Số điện thoại"),
        ("Mật khẩu",),
    ),
    (
        ("Nama pengguna", "Email", "Alamat email", "Nomor telepon"),
        ("Kata sandi", "Sandi"),
    ),
    (
        ("Nama pengguna", "E-mel", "Alamat e-mel"),
        ("Kata laluan",),
    ),
    (
        ("Pangalan ng gumagamit", "Email"),
        ("Password", "Kontrasenyas"),
    ),
    (
        ("用户名", "帳號", "账号", "邮箱", "电子邮箱", "電子郵件", "手机号",
         "手機號碼"),
        ("密码", "密碼", "登录密码"),
    ),
    (
        ("ユーザー名", "ユーザーID", "メールアドレス", "メール", "電話番号"),
        ("パスワード",),
    ),
    (
        ("사용자 이름", "아이디", "이메일", "이메일 주소", "휴대폰 번호"),
        ("비밀번호",),
    ),
    (
        ("Benutzername", "Nutzername", "E-Mail-Adresse", "E-Mail", "Email",
         "Telefonnummer"),
        ("Passwort", "Kennwort"),
    ),
    (
        ("Nom d utilisateur", "Identifiant", "Adresse e-mail", "E-mail",
         "Email", "Numéro de téléphone"),
        ("Mot de passe",),
    ),
    (
        ("Nombre de usuario", "Usuario", "Correo electrónico", "Correo",
         "Email", "Teléfono"),
        ("Contraseña", "Clave"),
    ),
    (
        ("Nome de usuário", "Utilizador", "E-mail", "Email",
         "Correio eletrónico", "Telefone"),
        ("Senha", "Palavra-passe"),
    ),
    (
        ("Nome utente", "Indirizzo email", "Email", "Telefono"),
        ("Password", "Parola d ordine"),
    ),
    (
        ("Gebruikersnaam", "E-mailadres", "E-mail", "Telefoonnummer"),
        ("Wachtwoord",),
    ),
    (
        ("Användarnamn", "E-post", "E-postadress", "Telefonnummer"),
        ("Lösenord",),
    ),
    (
        ("Brugernavn", "E-mail", "Telefonnummer"),
        ("Adgangskode",),
    ),
    (
        ("Brukernavn", "E-post", "Telefonnummer"),
        ("Passord",),
    ),
    (
        ("Käyttäjätunnus", "Sähköposti", "Puhelinnumero"),
        ("Salasana",),
    ),
    (
        ("Notandanafn", "Netfang"),
        ("Lykilorð",),
    ),
    (
        ("Kasutajanimi", "E-post"),
        ("Parool",),
    ),
    (
        ("Lietotājvārds", "E-pasts"),
        ("Parole",),
    ),
    (
        ("Vartotojo vardas", "El. paštas"),
        ("Slaptažodis",),
    ),
    (
        ("Nom d usuari", "Correu electrònic"),
        ("Contrasenya",),
    ),
    (
        ("Nome de usuario", "Correo electrónico"),
        ("Contrasinal",),
    ),
    (
        ("Erabiltzaile-izena", "Posta elektronikoa"),
        ("Pasahitza",),
    ),
    (
        ("Emri i përdoruesit", "Email"),
        ("Fjalëkalimi",),
    ),
    (
        ("Gebruikersnaam", "E-pos"),
        ("Wagwoord",),
    ),
    (
        ("Jina la mtumiaji", "Barua pepe"),
        ("Nenosiri",),
    ),
    (
        ("የተጠቃሚ ስም", "ኢሜይል"),
        ("የይለፍ ቃል",),
    ),
    (
        ("Sunan mai amfani", "Imel"),
        ("Kalmar sirri",),
    ),
    (
        ("Orukọ olumulo", "Imeeli"),
        ("Ọrọ igbaniwọle",),
    ),
    (
        ("Igama lomsebenzisi", "I-imeyili"),
        ("Iphasiwedi",),
    ),
    (
        ("Enw defnyddiwr", "E-bost"),
        ("Cyfrinair",),
    ),
    (
        ("Ainm úsáideora", "Ríomhphost"),
        ("Pasfhocal",),
    ),
    (
        ("Uzantnomo", "Retpoŝto"),
        ("Pasvorto",),
    ),
)

# ── ARIA labels ─────────────────────────────────────────────────────────────
_EMAIL_ARIA_EXACT = (
    "Email", "Email address", "E-mail", "E-mail address", "Email Address",
    "Username", "User name", "User Name", "User ID", "UserID", "User Id",
    "Login", "Log in", "Log In", "Sign in", "Sign In", "Account",
    "Account name", "Account Name", "Identifier", "Phone", "Phone number",
    "Phone Number", "Mobile", "Mobile number", "Mobile Number",
    "Telephone", "Email or username", "Email or Username",
    "Username or email", "Username or Email", "Email or phone",
    "Email or Phone", "User", "Your email", "Your Email",
    "Your username", "Your Username", "Your email address",
    "Your Email Address", "Your username or email", "Enter your email",
    "Enter your username", "Enter your email address",
    "Enter your username or email", "Email/Username", "Username/Email",
    "Email or phone number", "Username or phone", "Login ID",
    "Login ID or email", "Login name", "User account", "Account email",
    "Account ID", "Member ID", "Member name", "Customer email",
    "Customer ID", "Work email", "Work email address", "Business email",
    "Personal email", "School email", "Student email", "Staff email",
    "Employee email", "Corporate email", "Company email",
    "Organization email", "Organisation email", "Domain username",
    "Network username", "Network ID", "SAML username", "SSO username",
    "SSO email", "IdP username", "Federated username", "Principal",
    "User principal name", "Sign-in name", "Sign in name", "Sign-in ID",
    "Sign in ID", "Sign-in email", "Sign in email", "Sign-in username",
    "Sign in username", "Login email", "Login username", "Login account",
    "Account username", "Account login", "Email login",
    "Username login", "Email address or phone number",
    "Phone number or email", "Passkey", "Passkey username",
    "Security key", "Biometric login",
)

_EMAIL_ARIA_CONTAINS = (
    "email", "Email", "e-mail", "E-mail", "username", "Username",
    "user name", "User name", "user", "User", "login", "Login", "log in",
    "Log in", "sign in", "Sign in", "signin", "account", "Account",
    "identifier", "Identifier", "phone", "Phone", "mobile", "Mobile",
    "tel", "Tel", "ID", "id", "name", "Name", "mail", "Mail", "address",
    "Address", "user id", "User ID", "userid", "userId", "login id",
    "Login ID", "account name", "Account name", "member", "Member",
    "customer", "Customer", "work email", "Work email", "business email",
    "Business email", "corporate email", "Corporate email", "sso", "SSO",
    "saml", "SAML", "idp", "IdP", "principal", "Principal", "upn", "UPN",
    "passkey", "Passkey", "webauthn", "WebAuthn", "credential",
    "Credential", "identity", "Identity", "handle", "Handle", "nickname",
    "Nickname", "screen name", "Screen name", "alias", "Alias",
    "network id", "Network ID", "domain", "Domain", "employee id",
    "Employee ID", "student id", "Student ID", "customer id",
    "Customer ID", "member id", "Member ID", "account id", "Account ID",
    "login name", "Login name", "sign-in name", "Sign-in name",
    "email address", "Email address", "e-mail address",
    "E-mail address", "phone number", "Phone number", "mobile number",
    "Mobile number", "telephone", "Telephone", "contact", "Contact",
    "contact email", "Contact email", "contact number", "Contact number",
    "work phone", "Work phone", "cell", "Cell", "cellphone",
    "Cellphone", "whatsapp", "WhatsApp", "telegram", "Telegram",
    "wechat", "WeChat", "line id", "LINE ID", "kakao", "Kakao", "viber",
    "Viber", "signal", "Signal", "skype", "Skype", "msisdn", "MSISDN",
    "subscriber", "Subscriber", "subscriber number", "Subscriber number",
    "subscriber id", "Subscriber ID", "account number",
    "Account number", "membership", "Membership", "membership number",
    "Membership number", "loyalty", "Loyalty", "loyalty id", "Loyalty ID",
    "employee number", "Employee number", "staff id", "Staff ID",
    "badge", "Badge", "badge number", "Badge number", "access id",
    "Access ID", "network account", "Network account",
    "domain account", "Domain account", "windows account",
    "Windows account", "active directory", "Active Directory",
    "ad username", "AD username", "azure ad", "Azure AD", "entra",
    "Entra", "okta", "Okta", "auth0", "Auth0", "clerk", "Clerk",
    "supabase", "Supabase", "firebase", "Firebase", "keycloak",
    "Keycloak", "cognito", "Cognito", "amplify", "Amplify", "nextauth",
    "NextAuth", "auth.js", "Auth.js", "better auth", "Better Auth",
    "workos", "WorkOS", "stytch", "Stytch", "descope", "Descope",
)

_PASSWORD_ARIA_EXACT = (
    "Password", "Passwort", "Пароль", "Contraseña", "Mot de passe",
    "Senha", "Şifre", "Wachtwoord", "Passcode", "Pass phrase",
    "Passphrase", "Current password", "Your password",
    "Enter your password", "Enter password", "Kata sandi", "Salasana",
    "Lösenord", "Adgangskode", "Passord", "Heslo", "Hasło", "Jelszó",
    "Parolă", "Κωδικός", "Лозинка", "Гасло", "סיסמה", "كلمة المرور",
    "كلمة السر", "密码", "密碼", "パスワード", "비밀번호", "รหัสผ่าน",
    "Mật khẩu", "पासवर्ड", "পাসওয়ার্ড", "Парола", "Lozinka", "Zaporka",
    "Geslo", "Slaptažodis", "Parole", "Password or passcode",
    "Account password", "Login password", "Sign-in password",
    "Sign in password", "Secret", "Master password", "Master Password",
    "Vault password", "PIN", "PIN code", "Security code",
    "Access code", "Passphrase or password",
)

_PASSWORD_ARIA_CONTAINS = (
    "password", "Password", "passwd", "pass", "Pass", "pwd", "PWD",
    "passcode", "Passcode", "passphrase", "Passphrase", "pass phrase",
    "Pass phrase", "secret", "Secret", "pin", "PIN", "Пароль", "пароль",
    "Парола", "парола", "Лозинка", "лозинка", "Гасло", "гасло",
    "Passwort", "passwort", "Kennwort", "kennwort", "Contraseña",
    "contraseña", "Clave", "clave", "Mot de passe", "mot de passe",
    "Senha", "senha", "Palavra-passe", "palavra-passe", "Şifre", "şifre",
    "Parola", "parola", "Wachtwoord", "wachtwoord", "Lösenord",
    "lösenord", "Adgangskode", "adgangskode", "Passord", "passord",
    "Salasana", "salasana", "Heslo", "heslo", "Hasło", "hasło",
    "Jelszó", "jelszó", "Parolă", "parolă", "Κωδικός", "κωδικός",
    "סיסמה", "كلمة المرور", "كلمة السر", "密码", "密碼", "パスワード",
    "비밀번호", "รหัสผ่าน", "Mật khẩu", "mật khẩu", "पासवर्ड",
    "পাসওয়ার্ড", "Zaporka", "zaporka", "Geslo", "geslo",
    "Slaptažodis", "slaptažodis", "Parole", "parole", "Lozinka",
    "lozinka", "current password", "Current password",
    "master password", "Master password", "vault password",
    "Vault password", "account password", "Account password",
    "login password", "Login password", "sign-in password",
    "Sign-in password", "security code", "Security code",
    "access code", "Access code", "verification code",
    "Verification code", "one-time code", "One-time code",
    "one time password", "One time password", "otp", "OTP", "totp",
    "TOTP", "2fa", "2FA", "mfa", "MFA",
)

_SUBMIT_ARIA_CONTAINS = (
    "sign in", "Sign in", "sign-in", "Sign-in", "signin", "Signin",
    "log in", "Log in", "log-in", "Log-in", "login", "Login", "submit",
    "Submit", "continue", "Continue", "next", "Next", "proceed",
    "Proceed", "forward", "Forward", "enter", "Enter", "go", "Go",
    "send", "Send", "confirm", "Confirm", "verify", "Verify",
    "authenticate", "Authenticate", "authorize", "Authorize", "access",
    "Access", "unlock", "Unlock", "Войти", "войти", "Вход", "вход",
    "Увійти", "увійти", "Anmelden", "anmelden", "Einloggen",
    "einloggen", "Connexion", "connexion", "Se connecter",
    "se connecter", "Iniciar sesión", "iniciar sesión", "Acceder",
    "acceder", "Entrar", "entrar", "Iniciar sessão", "iniciar sessão",
    "Acessar", "acessar", "Giriş", "giriş", "Oturum aç", "oturum aç",
    "ログイン", "サインイン", "登录", "登入", "로그인", "تسجيل الدخول",
    "دخول", "เข้าสู่ระบบ", "Đăng nhập", "đăng nhập", "Masuk", "masuk",
    "Log masuk", "log masuk", "Σύνδεση", "σύνδεση", "Přihlásit",
    "přihlásit", "Zaloguj się", "zaloguj się", "Bejelentkezés",
    "bejelentkezés", "Conectare", "conectare", "Logga in", "logga in",
    "Log ind", "log ind", "Logg inn", "logg inn", "Kirjaudu",
    "kirjaudu", "Inloggen", "inloggen", "Aanmelden", "aanmelden",
    "Accedi", "accedi", "Weiter", "weiter", "Suivant", "suivant",
    "Siguiente", "siguiente", "Próximo", "próximo", "Далее", "далее",
    "Продолжить", "продолжить", "Volgende", "volgende", "Næste",
    "næste", "Neste", "neste", "Seuraava", "seuraava", "次へ", "下一步",
    "다음", "ถัดไป", "Tiếp tục", "tiếp tục", "Lanjutkan", "lanjutkan",
    "Berikutnya", "berikutnya", "İleri", "ileri", "Devam", "devam",
    "التالي", "متابعة", "הבא", "Επόμενο", "επόμενο", "Dalej", "dalej",
    "Pokračovat", "pokračovat", "Tovább", "tovább", "Continuă",
    "continuă", "Nästa", "nästa", "Jatka", "jatka", "Google", "GitHub",
    "Microsoft", "Apple", "Facebook", "LinkedIn", "Twitter", "Okta",
    "Auth0", "SAML", "SSO", "single sign-on", "Single sign-on",
    "OpenID", "OAuth", "passkey", "Passkey", "security key",
    "Security key", "biometric", "Biometric", "fingerprint",
    "Fingerprint", "face id", "Face ID", "touch id", "Touch ID",
    "windows hello", "Windows Hello", "webauthn", "WebAuthn",
)

_NEXT_ARIA_CONTAINS = (
    "next", "Next", "continue", "Continue", "proceed", "Proceed",
    "forward", "Forward", "step", "Step", "Weiter", "weiter", "Suivant",
    "suivant", "Siguiente", "siguiente", "Próximo", "próximo", "Далее",
    "далее", "Продолжить", "продолжить", "Volgende", "volgende",
    "Næste", "næste", "Neste", "neste", "Seuraava", "seuraava", "次へ",
    "下一步", "다음", "ถัดไป", "Tiếp tục", "tiếp tục", "Lanjutkan",
    "lanjutkan", "Berikutnya", "berikutnya", "İleri", "ileri", "Devam",
    "devam", "التالي", "متابعة", "הבא", "Επόμενο", "επόμενο", "Dalej",
    "dalej", "Pokračovat", "pokračovat", "Tovább", "tovább", "Continuă",
    "continuă", "Nästa", "nästa", "Jatka", "jatka",
)

# ── Class hooks ─────────────────────────────────────────────────────────────
# Class names follow the same ``<role><separator><part>`` shape as ids, so the
# same vocabulary is composed with class-typical parts.
_CLASS_BASES = {
    "email": (
        "login", "signin", "sign-in", "auth", "form", "input", "field",
        "text", "textbox", "email", "username", "user", "account",
        "identifier", "identity", "principal", "upn", "credential", "phone",
        "mobile", "tel", "contact", "member", "session",
    ),
    "password": (
        "password", "passwd", "pass", "pwd", "login-password",
        "signin-password", "auth-password", "user-password",
        "current-password", "form-password", "input-password",
        "field-password", "secret", "passcode",
    ),
    "submit": (
        "login", "signin", "sign-in", "auth", "submit", "continue", "next",
        "proceed", "forward", "primary", "cta", "action", "main", "form",
        "btn", "button",
    ),
    "next": (
        "next", "continue", "proceed", "forward", "step", "wizard", "flow",
        "onboarding", "multi-step", "login", "signin", "auth", "form",
        "btn", "button", "primary", "action", "cta", "main",
    ),
}

_CLASS_SUFFIXES = {
    "email": (
        "input", "field", "box", "text", "textbox", "text-field",
        "control", "element", "entry", "value", "name", "id", "form",
        "login", "email", "username", "account", "user", "identifier",
        "identity", "principal", "upn", "credential", "phone", "mobile",
        "tel", "contact", "member", "session", "wrapper", "container",
        "group", "lg", "sm", "md", "xs", "bordered", "primary",
        "secondary", "accent", "info", "success", "warning", "error",
        "ghost",
    ),
    "password": (
        "input", "field", "box", "text", "textbox", "text-field",
        "control", "element", "entry", "value", "name", "id", "form",
        "wrapper", "container", "group", "toggle", "visibility", "reveal",
        "show", "hide", "strength", "meter", "hint", "help", "error",
        "feedback", "validation", "requirement", "policy", "note",
        "label", "caption", "lg", "sm", "md", "xs",
    ),
    "submit": (
        "button", "btn", "submit", "action", "primary", "cta", "main",
        "block", "large", "small", "lg", "sm", "xs", "wide", "full",
        "rounded", "pill", "outline", "solid", "flat", "ghost", "link",
        "secondary", "accent", "success", "info", "warning", "error",
        "danger", "neutral", "dark", "light", "default", "brand",
    ),
    "next": (
        "button", "btn", "action", "primary", "cta", "main", "next",
        "continue", "forward", "step", "block", "lg", "sm", "outline",
        "ghost", "link",
    ),
}

# ── Framework hooks ─────────────────────────────────────────────────────────
# Component libraries ship stable class names and data-slot hooks; these are
# the highest-yield class selectors after the generic ones.
_EMAIL_FRAMEWORK = (
    "input.form-control", "input.form-control-lg", "input.form-control-sm",
    "input.form-control[type='email']", "input.form-control[type='text']",
    ".form-group input[type='email']", ".form-group input[type='text']",
    ".input-group input[type='email']", ".input-group input[type='text']",
    ".input-group-lg input", ".input-group-sm input",
    ".mb-3 input[type='email']", ".mb-3 input[type='text']",
    ".MuiInputBase-input", ".MuiOutlinedInput-input",
    ".MuiFilledInput-input", ".MuiInput-input",
    "input.MuiInputBase-input", "input.MuiOutlinedInput-input",
    "input.MuiFilledInput-input", "input.MuiInput-input",
    ".MuiInputBase-root input", ".MuiOutlinedInput-root input",
    ".MuiFilledInput-root input", ".MuiInput-root input",
    ".MuiTextField-root input", ".MuiFormControl-root input",
    ".MuiInputBase-input[type='email']",
    ".MuiOutlinedInput-input[type='email']",
    ".MuiInputBase-input[type='text']",
    ".MuiOutlinedInput-input[type='text']",
    ".MuiInputBase-input[autocomplete='username']",
    ".ant-input", "input.ant-input", ".ant-input-affix-wrapper input",
    ".ant-input-affix-wrapper .ant-input", ".ant-form-item input",
    ".ant-form-item-control-input input", ".ant-input[type='email']",
    ".ant-input[type='text']", ".ant-input-outlined",
    ".ant-input-borderless", ".ant-input-filled", ".ant-input-lg",
    ".ant-input-sm", ".ant-input-group-wrapper input",
    ".ant-input-wrapper input",
    ".chakra-input", "input.chakra-input", ".chakra-input__field",
    ".chakra-form-control input", ".chakra-field input",
    ".chakra-field__input", ".chakra-input[type='email']",
    ".chakra-input[type='text']", ".chakra-input-group input",
    ".chakra-input-group__field",
    ".mantine-TextInput-input", ".mantine-Input-input",
    ".mantine-InputWrapper-input", "input.mantine-TextInput-input",
    "input.mantine-Input-input", ".mantine-TextInput-root input",
    ".mantine-InputWrapper-root input",
    ".mantine-TextInput-input[type='email']",
    ".mantine-TextInput-input[type='text']",
    ".mantine-Input-input[type='text']",
    ".v-field__input", ".v-text-field input", ".v-text-field__slot input",
    ".v-input input", ".v-input__control input", ".v-field input",
    "input.v-field__input", ".v-text-field input[type='email']",
    ".v-text-field input[type='text']", ".v-field__input[type='text']",
    ".v-text-field--outlined input", ".v-text-field--filled input",
    ".v-text-field--solo input", ".v-text-field--enclosed input",
    ".v-text-field--variant-outlined input",
    ".v-text-field--variant-filled input",
    ".v-text-field--variant-solo input",
    ".v-text-field--variant-plain input",
    ".el-input__inner", "input.el-input__inner",
    ".el-input__wrapper input", ".el-input input",
    ".el-form-item input", ".el-form-item__content input",
    ".el-input-group input", ".el-input__inner[type='email']",
    ".el-input__inner[type='text']", ".el-input--large .el-input__inner",
    ".el-input--small .el-input__inner",
    ".el-input--default .el-input__inner",
    ".p-inputtext", "input.p-inputtext", ".p-inputtext-lg",
    ".p-inputtext-sm", ".p-inputwrapper input", ".p-float-label input",
    ".p-icon-field input", ".p-inputtext[type='email']",
    ".p-inputtext[type='text']",
    "[data-slot='input']", "[data-slot='field-input']",
    "[data-slot='input-group'] input", "[data-slot='form-field'] input",
    "[data-slot='input'][type='email']", "[data-slot='input'][type='text']",
    "[data-slot='input'][autocomplete='username']",
    "[data-slot='field'] input", "[data-slot='field-control'] input",
    "input.input", "input.input-bordered", "input.input-primary",
    "input.input-secondary", "input.input-accent", "input.input-info",
    "input.input-success", "input.input-warning", "input.input-error",
    "input.input-ghost", "input.input-lg", "input.input-md",
    "input.input-sm", "input.input-xs", ".form-control input.input",
    ".fieldset input.input",
    ".control input.input", ".field input.input", "input.input.is-large",
    "input.input.is-medium", "input.input.is-small",
    "input.input.is-rounded", ".field.is-grouped input.input",
    ".ui.input input", ".ui.input > input",
    ".ui.form input[type='email']", ".ui.form input[type='text']",
    ".ui.form .field input", ".ui.form .field input[type='email']",
    ".ui.form .field input[type='text']", ".ui.fluid.input input",
    ".ui.left.icon.input input", ".ui.input input[type='email']",
    ".ui.input input[type='text']",
    ".bx--text-input", "input.bx--text-input",
    ".bx--text-input__field-wrapper input", ".cds--text-input",
    "input.cds--text-input", ".cds--text-input__field-wrapper input",
    ".bx--text-input[type='email']", ".cds--text-input[type='email']",
    ".bx--text-input[type='text']", ".cds--text-input[type='text']",
    "input.ms-TextField-field", "input.ms-TextField-field",
    ".ms-TextField input", ".ms-TextField-fieldGroup input",
    ".fui-Input input", ".fui-Input__input", "input.fui-Input__input",
    "input.ms-TextField-field[type='email']",
    ".fui-Input__input[type='email']", ".fui-Input__input[type='text']",
    ".pf-c-form-control", ".pf-v5-c-form-control",
    ".pf-v6-c-form-control", "input.pf-c-form-control",
    "input.pf-v5-c-form-control", "input.pf-v6-c-form-control",
    ".pf-v5-c-form-control[type='email']",
    ".pf-v6-c-form-control[type='email']",
    ".pf-v5-c-form-control[type='text']",
    ".pf-v6-c-form-control[type='text']",
    ".usa-input", "input.usa-input", ".usa-form input[type='email']",
    ".usa-form input[type='text']", ".usa-input[type='email']",
    ".usa-input[type='text']", ".usa-fieldset input",
    ".govuk-input", "input.govuk-input", ".govuk-form-group input",
    ".govuk-input[type='email']", ".govuk-input[type='text']",
    ".govuk-form-group input[type='email']",
    ".govuk-form-group input[type='text']",
    ".slds-input", "input.slds-input", ".slds-form-element input",
    ".slds-form-element__control input", ".slds-input[type='email']",
    ".slds-input[type='text']",
    "input.sapMInputBaseInner", "input.sapMInputBaseInner",
    ".sapMInputBaseContentWrapper input", ".sapMInput input",
    "input.sapMInputBaseInner[type='email']",
    "input.sapMInputBaseInner[type='text']",
    ".oj-inputtext-input", "input.oj-inputtext-input",
    ".oj-form-layout input", ".oj-inputtext-input[type='text']",
    ".oj-inputtext-input[type='email']",
    ".login-form input", ".login input[type='text']",
    ".login input[type='email']", "#login-form input",
    ".aui-form input", ".field-group input",
    "input[class*='border-input']", "input[class*='rounded-md']",
    "input[class*='h-9']", "input[class*='w-full']",
)

_PASSWORD_FRAMEWORK = (
    "input.form-control[type='password']",
    ".form-group input[type='password']",
    ".input-group input[type='password']",
    ".MuiInputBase-input[type='password']",
    ".MuiOutlinedInput-input[type='password']",
    ".MuiFilledInput-input[type='password']",
    ".MuiInput-input[type='password']",
    ".MuiTextField-root input[type='password']",
    ".ant-input[type='password']",
    ".ant-input-affix-wrapper input[type='password']",
    ".ant-form-item input[type='password']",
    ".chakra-input[type='password']",
    ".chakra-input__field[type='password']",
    ".chakra-form-control input[type='password']",
    ".mantine-PasswordInput-input", ".mantine-PasswordInput-root input",
    ".mantine-Input-input[type='password']",
    ".mantine-InputWrapper-input[type='password']",
    ".v-field__input[type='password']",
    ".v-text-field input[type='password']",
    ".v-input input[type='password']",
    ".v-text-field--outlined input[type='password']",
    ".v-text-field--filled input[type='password']",
    ".v-text-field--solo input[type='password']",
    ".el-input__inner[type='password']",
    ".el-input input[type='password']",
    ".el-form-item input[type='password']",
    ".p-password-input", ".p-password input",
    ".p-password-input[type='password']",
    ".p-inputtext[type='password']",
    "[data-slot='input'][type='password']",
    "[data-slot='password-input'] input",
    "[data-slot='password-input']",
    "input.input[type='password']", "input.input-bordered[type='password']",
    "input.input-primary[type='password']",
    ".control input.input[type='password']",
    ".field input.input[type='password']",
    ".ui.input input[type='password']",
    ".ui.form input[type='password']",
    ".ui.form .field input[type='password']",
    ".bx--text-input[type='password']",
    ".cds--text-input[type='password']",
    "input.ms-TextField-field[type='password']",
    ".fui-Input__input[type='password']",
    "input.pf-v5-c-form-control[type='password']",
    "input.pf-v6-c-form-control[type='password']",
    ".usa-input[type='password']",
    ".govuk-input[type='password']",
    ".slds-input[type='password']",
    "input.sapMInputBaseInner[type='password']",
    ".oj-inputtext-input[type='password']",
    ".login-form input[type='password']",
    ".login input[type='password']",
    "#login-form input[type='password']",
    ".aui-form input[type='password']",
    "input[class*='border-input'][type='password']",
    "input[class*='rounded-md'][type='password']",
    "input[class*='h-9'][type='password']",
    "input[class*='w-full'][type='password']",
)

_SUBMIT_FRAMEWORK = (
    "button.btn", "button.btn-primary", "button.btn-lg",
    "button.btn-block", "button.btn-success", "button.btn-info",
    "button.btn-dark", "button.btn-secondary",
    "button.btn-outline-primary", "input.btn", "input.btn-primary",
    "input.btn-lg", "input.btn-block",
    "button.MuiButton-root", "button.MuiButton-root", ".MuiButton-contained",
    ".MuiButton-containedPrimary", ".MuiButtonBase-root",
    "button.MuiButtonBase-root", ".MuiLoadingButton-root",
    "button.MuiLoadingButton-root",
    ".ant-btn", "button.ant-btn", ".ant-btn-primary",
    "button.ant-btn-primary", ".ant-btn-lg", ".ant-btn-block",
    ".ant-btn-dangerous", ".ant-btn-default",
    ".chakra-button", "button.chakra-button",
    ".chakra-button[type='submit']", ".chakra-button--primary",
    ".mantine-Button-root", "button.mantine-Button-root",
    ".mantine-Button-filled", ".mantine-Button-filled[type='submit']",
    "button.v-btn", "button.v-btn", ".v-btn--variant-elevated",
    ".v-btn--variant-flat", ".v-btn--variant-outlined",
    ".v-btn--variant-text", ".v-btn--variant-tonal",
    ".v-btn--variant-plain", "button.v-btn--block",
    ".el-button", "button.el-button", ".el-button--primary",
    ".el-button--large", ".el-button--small",
    ".p-button", "button.p-button", ".p-button-primary",
    ".p-button-lg", ".p-button-sm",
    "[data-slot='button']", "button[data-slot='button']",
    "[data-slot='button'][type='submit']",
    "button.btn-secondary", "button.btn-accent", "button.btn-success",
    "button.btn-info", "button.btn-warning", "button.btn-error",
    "button.btn-neutral", "button.btn-ghost", "button.btn-link",
    "button.btn-outline", "button.btn-circle", "button.btn-square",
    "button.btn-wide", "button.btn-block", "button.btn-lg",
    "button.btn-md", "button.btn-sm", "button.btn-xs",
    "button.button", "button.button.is-primary",
    "button.button.is-link", "button.button.is-large",
    "button.button.is-medium", "button.button.is-small",
    "button.button.is-fullwidth", "button.button.is-rounded",
    ".ui.button", "button.ui.button", ".ui.primary.button",
    ".ui.fluid.button", ".ui.submit.button", ".ui.large.button",
    ".ui.basic.button", ".ui.inverted.button",
    "button.bx--btn", "button.bx--btn", ".bx--btn--primary",
    "button.cds--btn", "button.cds--btn", ".cds--btn--primary",
    "button.ms-Button", "button.ms-Button", ".ms-Button--primary",
    "button.fui-Button", "button.fui-Button", ".fui-Button--primary",
    ".pf-c-button", ".pf-v5-c-button", ".pf-v6-c-button",
    "button.pf-v5-c-button", "button.pf-v6-c-button",
    ".pf-v5-c-button.pf-m-primary", ".pf-v6-c-button.pf-m-primary",
    ".usa-button", "button.usa-button", ".govuk-button",
    "button.govuk-button", ".slds-button", "button.slds-button",
    ".slds-button_brand", ".sapMBtn", ".sapMBtnInner",
    "button.sapMBtnInner", ".oj-button-button",
    "button.oj-button-button",
    "button[class*='bg-primary']", "button[class*='rounded-md']",
    "button[class*='h-9']", "button[class*='w-full']",
    "button[class*='inline-flex']",
)

_NEXT_FRAMEWORK = (
    "button.btn", "button.btn-primary", "button.btn-secondary",
    "button.btn-outline", "button.btn-lg", "button.btn-block",
    "button.MuiButton-root", "button.MuiButton-root", ".MuiButton-contained",
    "button.MuiButton-outlined", ".ant-btn", "button.ant-btn",
    ".ant-btn-primary", ".ant-btn-default", ".chakra-button",
    "button.chakra-button", ".mantine-Button-root",
    "button.mantine-Button-root", "button.v-btn", "button.v-btn",
    ".el-button", "button.el-button", ".el-button--primary",
    ".p-button", "button.p-button", "[data-slot='button']",
    "button[data-slot='button']", "button.button", "button.button.is-primary",
    ".ui.button", "button.ui.button", "button.bx--btn", "button.bx--btn",
    "button.cds--btn", "button.cds--btn", "button.ms-Button", "button.ms-Button",
    "button.fui-Button", "button.fui-Button", ".pf-v5-c-button",
    "button.pf-v5-c-button", ".usa-button", "button.usa-button",
    ".govuk-button", "button.govuk-button", ".slds-button",
    "button.slds-button", ".sapMBtnInner", "button.sapMBtnInner",
    ".oj-button-button", "button.oj-button-button",
)

# ── Structural fallbacks ────────────────────────────────────────────────────
# These encode form semantics rather than names: the only text field in a form
# that also has a password field, the submit control of that form, and so on.
_EMAIL_STRUCTURAL = (
    "form input[type='email']:first-of-type",
    "form input[type='text']:first-of-type",
    "form input[type='email']:not([disabled])",
    "form input[type='email']:not([readonly])",
    "form input[type='email']:not([hidden])",
    "form input[type='email']:placeholder-shown",
    "form input[type='email'][required]",
    "form input[type='email'][autofocus]",
    "form input[type='email'][aria-required='true']",
    "form input[type='email'][inputmode='email']",
    "form input[inputmode='email']",
    "form input[type='text'][inputmode='email']",
    "form input[type='text'][autocomplete='username']",
    "form input[type='text'][autocomplete='email']",
    "form input[type='text'][autocapitalize='none']",
    "form input[type='text'][autocorrect='off']",
    "form input[type='text'][spellcheck='false']",
    "form input[type='text'][name*='user']",
    "form input[type='text'][id*='user']",
    "form input[type='text'][name*='login']",
    "form input[type='text'][id*='login']",
    "form input[type='text'][name*='mail']",
    "form input[type='text'][id*='mail']",
    "form input[type='text'][name*='account']",
    "form input[type='text'][id*='account']",
    "form input[type='text'][name*='identifier']",
    "form input[type='text'][id*='identifier']",
    "form input[type='text'][name*='phone']",
    "form input[type='text'][name*='mobile']",
    "form input[type='tel']",
    "form input[type='tel']:not([disabled])",
    "form input:not([type='password']):not([type='hidden']):not([type='checkbox']):not([type='radio']):not([type='submit']):not([type='button']):not([type='search'])",
    "form input:not([type='password']):not([type='hidden']):not([type='checkbox']):not([type='radio']):not([type='submit']):not([type='button']):not([type='search']):not([type='file'])",
    "form:has(input[type='password']) input[type='email']",
    "form:has(input[type='password']) input[type='text']:first-of-type",
    "form:has(input[type='password']) input:not([type='password']):not([type='hidden']):not([type='checkbox']):not([type='radio']):not([type='submit']):not([type='button'])",
    "form:has(input[autocomplete='current-password']) input[autocomplete='username']",
    "form:has(input[autocomplete='current-password']) input[type='email']",
    "form:has(input[type='password']) input[name*='user']",
    "form:has(input[type='password']) input[id*='user']",
    "form:has(input[type='password']) input[name*='email']",
    "form:has(input[type='password']) input[id*='email']",
    "form:has(input[type='password']) input[name*='login']",
    "form:has(input[type='password']) input[id*='login']",
    "form:has(input[type='password']) input[name*='account']",
    "form:has(input[type='password']) input[id*='account']",
    "form:has(input[type='password']) input[name*='identifier']",
    "form:has(input[type='password']) input[id*='identifier']",
    "form:has(input[type='password']) input[type='text']:not([name*='search'])",
    "form:has(input[type='password']) input[type='text']:not([id*='search'])",
    "form:has(input[type='password']) input[type='text']:not([placeholder*='search'])",
    "form:has(input[type='password']) input[type='text']:not([name*='coupon'])",
    "form:has(input[type='password']) input[type='text']:not([name*='promo'])",
    "form:has(input[type='password']) input[type='text']:not([name*='newsletter'])",
    "form:has(input[type='password']) input[type='text']:not([name*='zip'])",
    "form:has(input[type='password']) input[type='text']:not([name*='postal'])",
    "form:has(input[type='password']) input[type='text']:not([name*='quantity'])",
    "[role='dialog'] form:has(input[type='password']) input[type='email']",
    "dialog form:has(input[type='password']) input[type='email']",
    "main form:has(input[type='password']) input[type='email']",
    "section form:has(input[type='password']) input[type='email']",
    "div[role='main'] form:has(input[type='password']) input[type='email']",
    "[role='dialog'] input[type='email']",
    "dialog input[type='email']",
    "main input[type='email']",
    "section input[type='email']",
    "div[role='main'] input[type='email']",
    "form > input[type='text']:first-of-type",
    "form > div input[type='text']:first-of-type",
    "form > div > input[type='text']:first-of-type",
    "form div input[type='email']:first-of-type",
    "form input[type='text']:nth-of-type(1)",
    "form input[type='email']:nth-of-type(1)",
    "#login input[type='text']", ".login input[type='text']",
    "#signin input[type='text']", ".signin input[type='text']",
    "#auth input[type='text']", ".auth input[type='text']",
    "#login-form input[type='text']", ".login-form input[type='text']",
    "#loginForm input[type='text']", ".loginForm input[type='text']",
    "#signin-form input[type='text']", ".signin-form input[type='text']",
    "#signInForm input[type='text']", ".signInForm input[type='text']",
    "#auth-form input[type='text']", ".auth-form input[type='text']",
    "#authForm input[type='text']", ".authForm input[type='text']",
    "#login-container input[type='text']",
    ".login-container input[type='text']",
    "#login-wrapper input[type='text']", ".login-wrapper input[type='text']",
    "#login-box input[type='text']", ".login-box input[type='text']",
    "#login-panel input[type='text']", ".login-panel input[type='text']",
    "#login-card input[type='text']", ".login-card input[type='text']",
    "#login-page input[type='text']", ".login-page input[type='text']",
    "#login-section input[type='text']", ".login-section input[type='text']",
    "#login-area input[type='text']", ".login-area input[type='text']",
    "#login-modal input[type='text']", ".login-modal input[type='text']",
    "#login-dialog input[type='text']", ".login-dialog input[type='text']",
    "form input[type='text']:first-of-type",
    "form input[type='email']",
    "form input[type='text']",
)

_PASSWORD_STRUCTURAL = (
    "form input[type='password']:first-of-type",
    "form input[type='password']:not([disabled])",
    "form input[type='password']:not([readonly])",
    "form input[type='password']:not([hidden])",
    "form input[type='password']:not([aria-hidden='true'])",
    "form input[type='password'][required]",
    "form input[type='password'][autofocus]",
    "form input[type='password'][aria-required='true']",
    "form input[type='password'][autocomplete='current-password']",
    "form input[type='password'][autocomplete='password']",
    "form:has(input[type='password']) input[type='password']",
    "form:has(input[autocomplete='current-password']) input[type='password']",
    "form:has(input[name*='password']) input[type='password']",
    "form:has(input[id*='password']) input[type='password']",
    "[role='dialog'] input[type='password']",
    "dialog input[type='password']",
    "main input[type='password']",
    "section input[type='password']",
    "div[role='main'] input[type='password']",
    "form > input[type='password']",
    "form > div input[type='password']",
    "form > div > input[type='password']",
    "form div input[type='password']",
    "#login input[type='password']", ".login input[type='password']",
    "#signin input[type='password']", ".signin input[type='password']",
    "#auth input[type='password']", ".auth input[type='password']",
    "#login-form input[type='password']",
    ".login-form input[type='password']",
    "#loginForm input[type='password']", ".loginForm input[type='password']",
    "#signin-form input[type='password']",
    ".signin-form input[type='password']",
    "#signInForm input[type='password']",
    ".signInForm input[type='password']",
    "#auth-form input[type='password']", ".auth-form input[type='password']",
    "#authForm input[type='password']", ".authForm input[type='password']",
    "#login-container input[type='password']",
    ".login-container input[type='password']",
    "#login-wrapper input[type='password']",
    ".login-wrapper input[type='password']",
    "#login-box input[type='password']", ".login-box input[type='password']",
    "#login-panel input[type='password']",
    ".login-panel input[type='password']",
    "#login-card input[type='password']",
    ".login-card input[type='password']",
    "#login-page input[type='password']",
    ".login-page input[type='password']",
    "#login-section input[type='password']",
    ".login-section input[type='password']",
    "#login-area input[type='password']",
    ".login-area input[type='password']",
    "#login-modal input[type='password']",
    ".login-modal input[type='password']",
    "#login-dialog input[type='password']",
    ".login-dialog input[type='password']",
    "form input[type='password']",
)

_SUBMIT_STRUCTURAL = (
    "form button[type='submit']",
    "form button[type='submit']:not([disabled])",
    "form button[type='submit']:not([aria-disabled='true'])",
    "form button[type='submit']:not([hidden])",
    "form button[type='submit']:last-of-type",
    "form button[type='submit']:first-of-type",
    "form button:not([type='button'])",
    "form button:last-of-type",
    "form input[type='submit']",
    "form input[type='submit']:not([disabled])",
    "form input[type='image']",
    "form:has(input[type='password']) button[type='submit']",
    "form:has(input[type='password']) button:not([type='button'])",
    "form:has(input[type='password']) button:last-of-type",
    "form:has(input[type='password']) input[type='submit']",
    "form:has(input[type='password']) button",
    "form:has(input[autocomplete='current-password']) button[type='submit']",
    "form:has(input[name*='password']) button[type='submit']",
    "form > button[type='submit']",
    "form > div > button[type='submit']",
    "form > div > div > button[type='submit']",
    "form fieldset button[type='submit']",
    "[role='dialog'] form button[type='submit']",
    "dialog form button[type='submit']",
    "main form button[type='submit']",
    "section form button[type='submit']",
    "div[role='main'] form button[type='submit']",
    "[role='dialog'] button[type='submit']",
    "dialog button[type='submit']",
    "#login-form button", ".login-form button",
    "#loginForm button", ".loginForm button",
    "#signin-form button", ".signin-form button",
    "#signInForm button", ".signInForm button",
    "#auth-form button", ".auth-form button",
    "#authForm button", ".authForm button",
    "#login button", ".login button",
    "#signin button", ".signin button",
    "#auth button", ".auth button",
    "#login-container button", ".login-container button",
    "#login-wrapper button", ".login-wrapper button",
    "#login-box button", ".login-box button",
    "#login-panel button", ".login-panel button",
    "#login-card button", ".login-card button",
    "#login-page button", ".login-page button",
    "#login-section button", ".login-section button",
    "#login-area button", ".login-area button",
    "#login-modal button", ".login-modal button",
    "#login-dialog button", ".login-dialog button",
    "a[role='button']",
    "a[role='button'][data-testid*='login']",
    "a[role='button'][data-testid*='signin']",
    "a[role='button'][data-testid*='submit']",
    "a.btn", "a.btn-primary", "a.login-button", "a.login-btn",
    "a.signin-button", "a.signin-btn", "a.submit-button", "a.submit-btn",
    "a[href*='login']", "a[href*='signin']", "a[href*='sign-in']",
    "a[href*='auth']", "a[href*='oauth']", "a[href*='sso']",
    "a[href*='saml']", "a[href*='openid']",
    "a[href*='accounts.google.com']", "a[href*='github.com/login']",
    "a[href*='login.microsoftonline.com']",
    "a[href*='appleid.apple.com']", "a[href*='okta.com']",
    "a[href*='auth0.com']",
    "button[data-provider='google']", "button[data-provider='github']",
    "button[data-provider='microsoft']", "button[data-provider='apple']",
    "button[data-provider='saml']", "button[data-provider='sso']",
    "button[data-provider='passkey']", "button[data-provider='email']",
    "button[data-testid='google-login']",
    "button[data-testid='github-login']",
    "button[data-testid='microsoft-login']",
    "button[data-testid='apple-login']",
    "button[data-testid='sso-login']",
    "button[data-testid='passkey-login']",
    "button[data-testid='oauth-google']",
    "button[data-testid='oauth-github']",
    "button[data-testid='social-login']",
    "button[data-testid='provider-google']",
    "button[aria-label*='Google']", "button[aria-label*='GitHub']",
    "button[aria-label*='Microsoft']", "button[aria-label*='Apple']",
    "button[aria-label*='passkey']", "button[aria-label*='SSO']",
    "button[aria-label*='single sign-on']",
    "button[name='provider'][value='google']",
    "button[name='provider'][value='github']",
    "button[name='provider'][value='microsoft']",
    "button[name='provider'][value='apple']",
    "button[data-webauthn]", "[data-webauthn='true']",
    "button[data-testid='passkey-button']",
    "button[data-testid='sign-in-with-passkey']",
    "[data-testid='passkey-signin']",
    "button[aria-label*='security key']",
    "button[aria-label*='biometric']",
    "button[aria-label*='fingerprint']",
    "button[aria-label*='face id']",
    "button[aria-label*='touch id']",
    "button[aria-label*='Windows Hello']",
)

_NEXT_STRUCTURAL = (
    "form:has(input[type='password']) button[type='button']:last-of-type",
    "[role='dialog'] button[type='button']:last-of-type",
    "dialog button[type='button']:last-of-type",
    "form button[type='submit']:not([disabled])",
    "#login-form button[type='button']", ".login-form button[type='button']",
    "#signin-form button[type='button']",
    ".signin-form button[type='button']",
    "#auth-form button[type='button']", ".auth-form button[type='button']",
    "#login button[type='button']", ".login button[type='button']",
    "#signin button[type='button']", ".signin button[type='button']",
    "#auth button[type='button']", ".auth button[type='button']",
    "a[role='button'][href*='next']", "a[role='button'][href*='continue']",
    "a[href*='next']", "a[href*='continue']", "a[href*='step']",
    "form button[type='submit']",
)

# ── Value attributes ────────────────────────────────────────────────────────
_SUBMIT_VALUES = (
    "Sign in", "Signin", "Login", "Log in", "Submit", "Continue", "Next",
    "Proceed", "Enter", "Go", "Send", "Confirm", "Verify", "Authenticate",
    "Authorize", "Access", "Unlock", "Anmelden", "Einloggen", "Connexion",
    "Se connecter", "Iniciar sesión", "Acceder", "Entrar",
    "Iniciar sessão", "Acessar", "Войти", "Вход", "Увійти", "Giriş",
    "Oturum aç", "ログイン", "サインイン", "登录", "登入", "로그인",
    "تسجيل الدخول", "دخول", "เข้าสู่ระบบ", "Đăng nhập", "Masuk",
    "Log masuk", "Σύνδεση", "Přihlásit", "Zaloguj się", "Bejelentkezés",
    "Conectare", "Logga in", "Log ind", "Logg inn", "Kirjaudu",
    "Inloggen", "Aanmelden", "Accedi", "Weiter", "Suivant", "Siguiente",
    "Próximo", "Далее", "Продолжить", "Volgende", "Næste", "Neste",
    "Seuraava", "次へ", "下一步", "다음", "ถัดไป", "Tiếp tục",
    "Lanjutkan", "Berikutnya", "İleri", "Devam", "التالي", "متابعة",
    "הבא", "Επόμενο", "Dalej", "Pokračovat", "Tovább", "Continuă",
    "Nästa", "Jatka",
)

_NEXT_VALUES = (
    "Next", "Continue", "Proceed", "Forward", "Weiter", "Suivant",
    "Siguiente", "Próximo", "Далее", "Продолжить", "Volgende", "Næste",
    "Neste", "Seuraava", "次へ", "下一步", "다음", "ถัดไป", "Tiếp tục",
    "Lanjutkan", "Berikutnya", "İleri", "Devam", "التالي", "متابعة",
    "הבא", "Επόμενο", "Dalej", "Pokračovat", "Tovább", "Continuă",
    "Nästa", "Jatka",
)

# ── Fragment tokens ─────────────────────────────────────────────────────────
# Substring/prefix matches catch the long tail of decorated names such as
# ``ctl00_ContentPlaceHolder1_txtEmail`` without enumerating every prefix.
_EMAIL_FRAGMENT_TOKENS = (
    "email", "mail", "username", "user", "login", "signin", "sign-in",
    "account", "identifier", "identity", "phone", "mobile", "tel", "userid",
    "user-id", "user_id", "loginid", "login-id", "login_id", "accountname",
    "account-name", "account_name", "loginname", "login-name", "login_name",
    "emailaddress", "email-address", "email_address", "useremail",
    "user-email", "user_email", "loginemail", "login-email", "login_email",
    "signinemail", "signin-email", "signin_email", "idp", "saml", "sso",
    "upn", "principal", "member", "credential", "uname", "uid", "usr",
    "nick", "handle", "screenname", "alias", "contact", "msisdn",
    "phone-number", "phonenumber", "phone_number", "mobilenumber",
    "mobile-number", "mobile_number", "telnumber", "tel-number",
    "tel_number",
)

_PASSWORD_FRAGMENT_TOKENS = (
    "password", "passwd", "pass", "pwd", "passcode", "passphrase",
    "secret", "loginpassword", "login-password", "login_password",
    "signinpassword", "signin-password", "signin_password",
    "authpassword", "auth-password", "auth_password", "userpassword",
    "user-password", "user_password", "currentpassword",
    "current-password", "current_password", "formpassword",
    "form-password", "form_password", "inputpassword", "input-password",
    "input_password", "fieldpassword", "field-password", "field_password",
    "passwordinput", "password-input", "password_input", "passwordfield",
    "password-field", "password_field", "passwordbox", "password-box",
    "password_box", "passwort", "пароль", "senha", "contraseña",
    "motdepasse", "mot-de-passe", "mot_de_passe", "wachtwoord", "şifre",
    "sifre", "passord", "lösenord", "salasana", "heslo", "hasło", "haslo",
    "jelszó", "jelszo", "parolă", "parola", "κωδικός", "密码", "パスワード",
    "비밀번호",
)

_SUBMIT_FRAGMENT_TOKENS = (
    "login", "signin", "sign-in", "submit", "auth", "continue", "next",
    "proceed", "forward", "primary", "cta", "action", "main", "form",
    "btn", "button", "log-in", "log_in", "sign_in", "signIn",
    "loginbutton", "signinbutton", "submitbutton",
)

_NEXT_FRAGMENT_TOKENS = (
    "next", "continue", "proceed", "forward", "step", "wizard", "flow",
    "onboarding", "multi-step", "login", "signin", "auth", "form", "btn",
    "button", "primary", "action", "cta", "main",
)

_PASSWORD_ID_BASES = (
    "password", "passwd", "pass", "pwd", "login-password",
    "signin-password", "auth-password", "user-password",
    "current-password", "form-password", "input-password",
    "field-password",
)

_PASSWORD_ID_SUFFIXES = (
    "", "-input", "_input", "Input", "-field", "_field", "Field", "-box",
    "_box", "Box", "-text", "_text", "Text", "-control", "_control",
    "Control",
)

# ── Composition ─────────────────────────────────────────────────────────────


def _dedupe(values: Sequence[str]) -> List[str]:
    """Drop case-insensitive repeats while keeping the first occurrence."""
    seen = set()
    unique: List[str] = []
    for value in values:
        key = value.casefold()
        if key in seen:
            continue
        seen.add(key)
        unique.append(value)
    return unique


def _compose(prefix: str, bases: Sequence[str], suffixes: Sequence[str]) -> List[str]:
    return [f"{prefix}{base}{suffix}" for base in bases for suffix in suffixes]


def _attributes(tag: str, attributes: Sequence[str], values: Sequence[str]) -> List[str]:
    return [
        f"{tag}[{attribute}='{value}']"
        for attribute in attributes
        for value in values
    ]


def _localized(index: int) -> List[str]:
    """Flatten the identity (0) or password (1) words of every language."""
    return [word for pair in _LOCALIZED_FIELD_WORDS for word in pair[index]]


def _fragments(tag: str, tokens: Sequence[str]) -> List[str]:
    selectors: List[str] = []
    for token in tokens:
        selectors.append(f"{tag}[id*='{token}']")
        selectors.append(f"{tag}[name*='{token}']")
        selectors.append(f"{tag}[id^='{token}']")
        selectors.append(f"{tag}[name^='{token}']")
    return selectors


def _email_selectors() -> List[str]:
    selectors: List[str] = []
    selectors += [f"input#{value}" for value in _EMAIL_IDS]
    selectors += _compose("input#", _ID_BASES, _ID_SUFFIXES)
    selectors += [f"input[name='{value}']" for value in _EMAIL_NAMES]
    selectors += [f"input[autocomplete='{value}']" for value in _EMAIL_AUTOCOMPLETE]
    selectors += [
        f"input[autocomplete~='{value}']"
        for value in ("username", "email", "webauthn")
    ]
    selectors += [
        f"input[autocomplete*='{value}']"
        for value in ("username", "email", "webauthn")
    ]
    selectors += [
        "input[type='email']",
        "input[type='tel']",
        "input[type='email'][required]",
        "input[type='email'][autofocus]",
        "input[type='email'][inputmode='email']",
        "input[inputmode='email']",
        "input[type='text'][inputmode='email']",
        "input[type='text'][autocomplete='username']",
        "input[type='text'][autocomplete='email']",
        "input[type='email']:not([disabled])",
        "input[type='email']:not([readonly])",
        "input[type='email']:not([hidden])",
        "input[type='email']:placeholder-shown",
        "input[type='email'][aria-required='true']",
        "input[type='email'][spellcheck='false']",
        "input[type='text'][spellcheck='false']",
        "input[type='text'][autocapitalize='none']",
        "input[type='text'][autocorrect='off']",
    ]
    selectors += _attributes("input", _PRIMARY_TEST_ATTRIBUTES, _EMAIL_TEST_VALUES)
    selectors += _attributes(
        "input", _SECONDARY_TEST_ATTRIBUTES, _EMAIL_TEST_VALUES[:8]
    )
    selectors += [f"input[aria-label='{value}']" for value in _EMAIL_ARIA_EXACT]
    selectors += [f"input[aria-label*='{value}']" for value in _EMAIL_ARIA_CONTAINS]
    selectors += [f"input[placeholder*='{value}']" for value in _localized(0)]
    selectors += [
        f"input[placeholder='{value}']"
        for value in ("Email", "Username", "Email address", "User name", "Login", "Phone")
    ]
    selectors += _fragments("input", _EMAIL_FRAGMENT_TOKENS)
    selectors += [
        f"input.{value}"
        for value in _compose("", _CLASS_BASES["email"], _CLASS_SUFFIXES["email"][:12])
    ]
    selectors += list(_EMAIL_FRAMEWORK)
    selectors += list(_EMAIL_STRUCTURAL)
    return selectors


def _password_selectors() -> List[str]:
    selectors: List[str] = []
    selectors += [f"input#{value}" for value in _PASSWORD_IDS]
    selectors += _compose("input#", _PASSWORD_ID_BASES, _PASSWORD_ID_SUFFIXES)
    selectors += [f"input[name='{value}']" for value in _PASSWORD_NAMES]
    selectors += [
        f"input[autocomplete='{value}']" for value in _PASSWORD_AUTOCOMPLETE
    ]
    selectors += [
        f"input[autocomplete~='{value}']"
        for value in ("current-password", "password", "webauthn")
    ]
    selectors += [
        f"input[autocomplete*='{value}']"
        for value in ("current-password", "password", "webauthn")
    ]
    selectors += [
        "input[type='password']",
        "input[type='password']:not([disabled])",
        "input[type='password']:not([readonly])",
        "input[type='password']:not([hidden])",
        "input[type='password'][autocomplete='current-password']",
        "input[type='password'][autocomplete='password']",
        "input[type='password'][required]",
        "input[type='password'][aria-required='true']",
    ]
    selectors += _attributes("input", _PRIMARY_TEST_ATTRIBUTES, _PASSWORD_TEST_VALUES)
    selectors += _attributes(
        "input", _SECONDARY_TEST_ATTRIBUTES, _PASSWORD_TEST_VALUES[:8]
    )
    selectors += [f"input[aria-label='{value}']" for value in _PASSWORD_ARIA_EXACT]
    selectors += [
        f"input[aria-label*='{value}']" for value in _PASSWORD_ARIA_CONTAINS
    ]
    selectors += [f"input[placeholder*='{value}']" for value in _localized(1)]
    selectors += [
        f"input[placeholder='{value}']"
        for value in ("Password", "Passcode", "Passphrase", "Current password")
    ]
    selectors += _fragments("input", _PASSWORD_FRAGMENT_TOKENS)
    selectors += [
        f"input.{value}"
        for value in _compose(
            "", _CLASS_BASES["password"], _CLASS_SUFFIXES["password"][:12]
        )
    ]
    selectors += list(_PASSWORD_FRAMEWORK)
    selectors += list(_PASSWORD_STRUCTURAL)
    return selectors


def _submit_selectors() -> List[str]:
    selectors: List[str] = []
    selectors += [f"button#{value}" for value in _SUBMIT_IDS]
    selectors += [f"input#{value}" for value in _SUBMIT_IDS]
    selectors += [f"button[name='{value}']" for value in _SUBMIT_NAMES]
    selectors += [f"input[name='{value}']" for value in _SUBMIT_NAMES]
    selectors += [
        "button[type='submit']",
        "input[type='submit']",
        "input[type='image']",
        "button[type='submit']:not([disabled])",
        "input[type='submit']:not([disabled])",
        "button[type='submit'][form]",
        "button[type='submit'][aria-label]",
        "input[type='submit'][value]",
    ]
    selectors += _attributes("button", _PRIMARY_TEST_ATTRIBUTES, _SUBMIT_TEST_VALUES)
    selectors += _attributes(
        "button", _SECONDARY_TEST_ATTRIBUTES, _SUBMIT_TEST_VALUES[:8]
    )
    selectors += [
        f"button[aria-label*='{value}']" for value in _SUBMIT_ARIA_CONTAINS
    ]
    selectors += [f"input[value='{value}']" for value in _SUBMIT_VALUES]
    selectors += [
        f"button.{value}"
        for value in _compose("", _CLASS_BASES["submit"], _CLASS_SUFFIXES["submit"][:12])
    ]
    selectors += list(_SUBMIT_FRAMEWORK)
    selectors += list(_SUBMIT_STRUCTURAL)
    return selectors


def _next_selectors() -> List[str]:
    selectors: List[str] = []
    selectors += [f"button#{value}" for value in _NEXT_IDS]
    selectors += [f"input#{value}" for value in _NEXT_IDS]
    selectors += [f"button[name='{value}']" for value in _NEXT_NAMES]
    selectors += [f"input[name='{value}']" for value in _NEXT_NAMES]
    selectors += _attributes("button", _PRIMARY_TEST_ATTRIBUTES, _NEXT_TEST_VALUES)
    selectors += _attributes(
        "button", _SECONDARY_TEST_ATTRIBUTES, _NEXT_TEST_VALUES[:8]
    )
    selectors += [f"button[aria-label*='{value}']" for value in _NEXT_ARIA_CONTAINS]
    selectors += [f"input[value='{value}']" for value in _NEXT_VALUES]
    selectors += [
        f"button.{value}"
        for value in _compose("", _CLASS_BASES["next"], _CLASS_SUFFIXES["next"][:10])
    ]
    selectors += list(_NEXT_FRAMEWORK)
    selectors += list(_NEXT_STRUCTURAL)
    return selectors


_BUILDERS: Dict[str, Callable[[], List[str]]] = {
    "email": _email_selectors,
    "password": _password_selectors,
    "submit": _submit_selectors,
    "next": _next_selectors,
}


def build_field_selectors() -> Dict[str, List[str]]:
    """Return the ordered, case-insensitively unique corpus per field role."""
    return {kind: _dedupe(builder()) for kind, builder in _BUILDERS.items()}


def corpus_counts() -> Dict[str, int]:
    """Selector count per field role plus the total."""
    corpus = build_field_selectors()
    counts = {kind: len(values) for kind, values in corpus.items()}
    counts["total"] = sum(counts.values())
    return counts

# ── Browser probe ───────────────────────────────────────────────────────────
# One round trip per document: the page evaluates the ordered corpus itself and
# returns the first usable match, so corpus size costs milliseconds instead of
# one Selenium call per selector. Open shadow roots are searched too, which a
# CSS selector alone cannot reach.

_PROBE_TEMPLATE = """
return (function (selectors, kind) {
  var roots = [document];
  function collect(root) {
    var nodes;
    try { nodes = root.querySelectorAll('*'); } catch (error) { return; }
    for (var i = 0; i < nodes.length; i++) {
      var shadow = nodes[i].shadowRoot;
      if (shadow) { roots.push(shadow); collect(shadow); }
    }
  }
  try { collect(document); } catch (error) {}
  function usable(element) {
    var style = null;
    try { style = window.getComputedStyle(element); } catch (error) { style = null; }
    if (style) {
      if (style.visibility === 'hidden' || style.display === 'none') { return false; }
      if (style.opacity !== '' && parseFloat(style.opacity) === 0) { return false; }
    }
    if (element.hidden) { return false; }
    var rect = element.getBoundingClientRect();
    if (!(element.offsetWidth || element.offsetHeight || rect.width || rect.height)) {
      return false;
    }
    if (kind === 'email' || kind === 'password') {
      if (element.disabled) { return false; }
    }
    if (kind === 'password' && String(element.type || '').toLowerCase() !== 'password') {
      return false;
    }
    return true;
  }
  for (var s = 0; s < selectors.length; s++) {
    for (var r = 0; r < roots.length; r++) {
      var element = null;
      try { element = roots[r].querySelector(selectors[s]); } catch (error) { element = null; }
      if (element && usable(element)) { return [s, selectors[s], element]; }
    }
  }
  return null;
})(__SELECTORS__, __KIND__)
"""


def _identity(value: Any) -> Any:
    return value


def build_probe_script(selectors: Sequence[str], field_kind: str) -> str:
    """Return the page-side script that resolves the first usable selector."""
    payload = json.dumps(list(selectors), ensure_ascii=False)
    kind = json.dumps(str(field_kind))
    return _PROBE_TEMPLATE.replace("__SELECTORS__", payload).replace("__KIND__", kind)


def probe_document(
    browser: Any,
    selectors: Sequence[str],
    field_kind: str,
    run_sync: Optional[Callable[[Any], Any]] = None,
    script: Optional[str] = None,
) -> Optional[Tuple[int, str, Any]]:
    """Resolve the first usable selector in the current document.

    Returns ``(corpus_index, selector, element)`` or ``None``. Transport errors
    propagate so the caller can fall back to a per-selector sweep. Pass
    ``script`` to reuse one rendered probe across frames.
    """
    run_sync = run_sync or _identity
    script = script or build_probe_script(selectors, field_kind)
    result = run_sync(browser.execute_script(script))
    if not isinstance(result, (list, tuple)) or len(result) < 3:
        return None
    index, selector, element = result[0], result[1], result[2]
    if element is None or not selector:
        return None
    try:
        index = int(index)
    except (TypeError, ValueError):
        return None
    return index, str(selector), element


def _collect_frame_matches(
    browser: Any,
    selectors: Sequence[str],
    field_kind: str,
    run_sync: Callable[[Any], Any],
    chain: Tuple[Any, ...],
    matches: List[Tuple[int, str, Any, Tuple[Any, ...]]],
    script: str,
) -> None:
    try:
        frames = list(run_sync(browser.find_elements("tag name", "iframe")) or [])
        frames += list(run_sync(browser.find_elements("tag name", "frame")) or [])
    except Exception:
        return
    for frame in frames:
        try:
            run_sync(browser.switch_to.frame(frame))
        except Exception:
            continue
        try:
            found = probe_document(browser, selectors, field_kind, run_sync, script)
            if found:
                matches.append((found[0], found[1], found[2], chain + (frame,)))
            _collect_frame_matches(
                browser, selectors, field_kind, run_sync, chain + (frame,), matches, script
            )
        except Exception:
            pass
        finally:
            try:
                run_sync(browser.switch_to.parent_frame())
            except Exception:
                pass


def _enter_frame_chain(
    browser: Any, chain: Tuple[Any, ...], run_sync: Callable[[Any], Any]
) -> None:
    try:
        run_sync(browser.switch_to.default_content())
    except Exception:
        return
    for frame in chain:
        try:
            run_sync(browser.switch_to.frame(frame))
        except Exception:
            return


def probe_frames(
    browser: Any,
    selectors: Sequence[str],
    field_kind: str,
    run_sync: Optional[Callable[[Any], Any]] = None,
) -> Optional[Tuple[str, Any]]:
    """Resolve the earliest usable selector across the document and its frames.

    The corpus order stays authoritative: a selector that appears earlier in the
    list wins even when it only matches inside a frame. The browser is left in
    the frame that produced the match, mirroring the per-selector sweep.
    """
    run_sync = run_sync or _identity
    script = build_probe_script(selectors, field_kind)
    matches: List[Tuple[int, str, Any, Tuple[Any, ...]]] = []
    found = probe_document(browser, selectors, field_kind, run_sync, script)
    if found:
        matches.append((found[0], found[1], found[2], ()))
    _collect_frame_matches(
        browser, selectors, field_kind, run_sync, (), matches, script
    )
    if not matches:
        return None
    index, selector, element, chain = min(matches, key=lambda match: match[0])
    _enter_frame_chain(browser, chain, run_sync)
    return selector, element

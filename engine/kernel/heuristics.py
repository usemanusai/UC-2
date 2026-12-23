# engine/kernel/heuristics.py
# Exhaustive heuristic collections, multi-language detection strings, and CSS selectors.

from engine.kernel.selector_corpus import build_field_selectors

# Exhaustive CSS selector lists covering virtually ALL login page patterns
# across all major websites, CMS platforms, and authentication providers.
# The corpus is composed in ``selector_corpus`` from vocabularies rather than
# hand-listed here; that module documents the ordering contract.
_HEURISTIC_SELECTORS = build_field_selectors()

# Exhaustive multi-language error text patterns for detecting login failures.
_ERROR_TEXT_PATTERNS = {
    "invalid_credentials": [
        # ── English ──
        "incorrect password", "incorrect username", "incorrect login",
        "incorrect email", "incorrect credentials",
        "invalid password", "invalid username", "invalid login",
        "invalid email", "invalid credentials",
        "wrong password", "wrong username", "wrong login", "wrong email",
        "wrong credentials",
        "bad password", "bad credentials",
        "login failed", "sign in failed", "signin failed",
        "authentication failed", "auth failed",
        "account not found", "user not found", "email not found",
        "no account found", "doesn't exist", "does not exist",
        "not recognized", "unrecognized",
        "password is incorrect",
        "password you entered",
        "username you entered",
        "we couldn't find",
        "we could not find", "username is incorrect",
        "password doesn't match", "password does not match",
        "the email and password", "email or password",
        "username or password", "login or password",
        "could not sign you in", "unable to sign in",
        "unable to log in", "could not log you in",
        "access denied", "login denied", "forbidden",
        "please try again", "try again",
        "check your credentials", "verify your credentials",
        "we didn't recognize", "we did not recognize",
        "this account has been", "your account has been",
        "too many attempts", "too many failed",
        "account locked", "account disabled", "account suspended",
        "account blocked", "temporarily locked",
        # ── Russian ──
        "неверный пароль", "неверный логин", "неверные данные",
        "неверное имя пользователя", "неверный email",
        "неправильный пароль", "неправильный логин",
        "неправильное имя пользователя",
        "ошибка входа", "ошибка авторизации", "ошибка аутентификации",
        "неверная пара логин", "неверная комбинация",
        "логин или пароль", "пароль или логин",
        "пользователь не найден", "аккаунт не найден",
        "учётная запись не найдена", "учетная запись не найдена",
        "доступ запрещён", "доступ запрещен", "доступ закрыт",
        "попробуйте ещё раз", "попробуйте еще раз",
        "вы ввели неверный", "вы ввели неправильный",
        "проверьте правильность", "проверьте данные",
        "аккаунт заблокирован", "учётная запись заблокирована",
        "слишком много попыток",
        # ── Ukrainian ──
        "невірний пароль", "невірний логін", "невірні дані",
        "помилка входу", "помилка авторизації",
        "неправильний пароль", "неправильний логін",
        "спробуйте ще раз",
        # ── German ──
        "falsches passwort", "falscher benutzername",
        "ungültiges passwort", "ungültiger benutzername",
        "falsche anmeldedaten", "ungültige anmeldedaten",
        "anmeldung fehlgeschlagen", "login fehlgeschlagen",
        "zugang verweigert", "konto gesperrt",
        "benutzername oder passwort",
        "versuchen sie es erneut",
        # ── French ──
        "mot de passe incorrect", "identifiant incorrect",
        "mot de passe invalide", "identifiant invalide",
        "identifiants incorrects", "identifiants invalides",
        "connexion échouée", "échec de connexion",
        "accès refusé", "compte bloqué",
        "nom d'utilisateur ou mot de passe",
        "veuillez réessayer",
        # ── Spanish ──
        "contraseña incorrecta", "usuario incorrecto",
        "contraseña inválida", "usuario inválido",
        "credenciales incorrectas", "credenciales inválidas",
        "inicio de sesión fallido", "error de inicio de sesión",
        "acceso denegado", "cuenta bloqueada",
        "nombre de usuario o contraseña",
        "intente de nuevo", "inténtelo de nuevo",
        # ── Portuguese ──
        "senha incorreta", "usuário incorreto",
        "senha inválida", "usuário inválido",
        "credenciais incorretas", "credenciais inválidas",
        "login falhou", "erro de login",
        "acesso negado", "conta bloqueada",
        "nome de usuário ou senha",
        "tente novamente",
        # ── Italian ──
        "password errata", "username errato",
        "password non valida", "credenziali errate",
        "accesso negato", "account bloccato",
        "nome utente o password",
        "riprova",
        # ── Turkish ──
        "yanlış şifre", "yanlış kullanıcı adı",
        "geçersiz şifre", "geçersiz kullanıcı adı",
        "giriş başarısız", "hatalı giriş",
        "erişim reddedildi", "hesap kilitli",
        "kullanıcı adı veya şifre",
        "tekrar deneyin",
        # ── Arabic ──
        "كلمة المرور غير صحيحة", "اسم المستخدم غير صحيح",
        "بيانات الاعتماد غير صحيحة",
        "فشل تسجيل الدخول", "خطأ في تسجيل الدخول",
        "تم رفض الوصول", "الحساب مقفل",
        "اسم المستخدم أو كلمة المرور",
        "حاول مرة أخرى",
        # ── Chinese (Simplified) ──
        "密码错误", "用户名错误", "密码不正确", "用户名不正确",
        "登录失败", "认证失败", "验证失败",
        "账户被锁定", "账户已锁定", "账号已锁定",
        "用户名或密码", "请重试", "再试一次",
        "凭证无效", "凭据错误",
        # ── Chinese (Traditional) ──
        "密碼錯誤", "使用者名稱錯誤", "登入失敗",
        "帳戶已鎖定", "使用者名稱或密碼", "請重試",
        # ── Japanese ──
        "パスワードが正しくありません", "ユーザー名が正しくありません",
        "パスワードが違います", "ログインに失敗",
        "認証に失敗", "アカウントがロック",
        "ユーザー名またはパスワード", "もう一度お試し",
        "メールアドレスまたはパスワード",
        # ── Korean ──
        "비밀번호가 올바르지 않습니다", "사용자 이름이 올바르지 않습니다",
        "비밀번호가 틀렸습니다", "로그인 실패",
        "인증 실패", "계정이 잠겼습니다",
        "아이디 또는 비밀번호", "다시 시도",
        # ── Polish ──
        "błędne hasło", "nieprawidłowe hasło",
        "nieprawidłowa nazwa użytkownika",
        "logowanie nie powiodło się",
        "nazwa użytkownika lub hasło",
        "spróbuj ponownie",
        # ── Czech ──
        "nesprávné heslo", "neplatné heslo",
        "přihlášení se nezdařilo",
        "uživatelské jméno nebo heslo",
        "zkuste to znovu",
        # ── Dutch ──
        "onjuist wachtwoord", "ongeldig wachtwoord",
        "inloggen mislukt", "aanmelden mislukt",
        "gebruikersnaam of wachtwoord",
        "probeer het opnieuw",
        # ── Thai ──
        "รหัสผ่านไม่ถูกต้อง", "ชื่อผู้ใช้ไม่ถูกต้อง",
        "เข้าสู่ระบบล้มเหลว",
        "ชื่อผู้ใช้หรือรหัสผ่าน", "ลองอีกครั้ง",
        # ── Vietnamese ──
        "mật khẩu không đúng", "tên đăng nhập không đúng",
        "đăng nhập thất bại",
        "tên đăng nhập hoặc mật khẩu", "thử lại",
        # ── Indonesian / Malay ──
        "kata sandi salah", "nama pengguna salah",
        "login gagal", "masuk gagal",
        "nama pengguna atau kata sandi", "coba lagi",
        # ── Hindi ──
        "गलत पासवर्ड", "गलत उपयोगकर्ता नाम",
        "लॉगिन विफल", "पुन: प्रयास करें",
        # ── Greek ──
        "λάθος κωδικός", "λανθασμένος κωδικός",
        "αποτυχία σύνδεσης", "δοκιμάστε ξανά",
        # ── Swedish, Norwegian, Danish, Finnish ──
        "felaktigt lösenord", "ugyldig passord", "forkert adgangskode",
        "väärä salasana",
        "inloggningen misslyckades",
        "innlogging mislyktes",
        "login mislykkedes",
        "kirjautuminen epäonnistui",
        # ── Hebrew ──
        "סיסמה שגויה", "שם משתמש שגוי",
        "כניסה נכשלה", "נסה שוב",
        # ── Romanian ──
        "parolă incorectă", "autentificare eșuată",
        "numele de utilizator sau parola", "încercați din nou",
        # ── Hungarian ──
        "helytelen jelszó", "bejelentkezés sikertelen",
        "felhasználónév vagy jelszó", "próbálja újra",
    ],
    "captcha_error": [
        # ── English ──
        "captcha", "CAPTCHA", "Captcha",
        "verification failed", "verification error",
        "captcha incorrect", "captcha wrong", "captcha invalid",
        "captcha expired", "captcha failed",
        "security check failed", "security verification failed",
        "please complete the captcha", "please solve the captcha",
        "robot verification", "bot verification",
        "human verification", "are you a robot",
        "prove you are human", "prove you're human",
        "verify you are human", "confirm you are human",
        "check the box", "not a robot",
        "solve the challenge", "complete the challenge",
        "recaptcha", "reCAPTCHA", "ReCAPTCHA",
        "hcaptcha", "hCaptcha",
        "turnstile",
        "challenge failed", "challenge expired",
        # ── Russian ──
        "капча", "КАПЧА", "Капча",
        "каптча",
        "проверка не пройдена", "проверка не удалась",
        "неверная капча", "неправильная капча",
        "код с картинки", "введите код",
        "защитный код", "код подтверждения",
        "антибот", "проверка безопасности",
        # ── Ukrainian ──
        "перевірка не пройдена", "невірна капча",
        # ── German ──
        "captcha falsch", "sicherheitsprüfung fehlgeschlagen",
        "captcha ungültig", "bestätigungscode",
        # ── French ──
        "captcha incorrect", "vérification échouée",
        "captcha invalide", "code de sécurité",
        # ── Spanish ──
        "captcha incorrecto", "verificación fallida",
        "captcha inválido", "código de seguridad",
        # ── Portuguese ──
        "captcha incorreto", "verificação falhou",
        "captcha inválido", "código de segurança",
        # ── Turkish ──
        "captcha yanlış", "doğrulama başarısız",
        "güvenlik kodu",
        # ── Arabic ──
        "رمز التحقق خاطئ", "فشل التحقق",
        "رمز الأمان",
        # ── Chinese ──
        "验证码错误", "验证码不正确", "验证码过期",
        "验证失败", "安全验证", "图形验证码",
        "驗證碼錯誤", "驗證碼不正確",
        # ── Japanese ──
        "キャプチャ", "認証コードが正しくありません",
        "セキュリティチェック",
        # ── Korean ──
        "보안 문자", "인증 코드가 올바르지 않습니다",
        "보안 확인 실패",
        # ── Polish ──
        "captcha niepoprawna", "weryfikacja nie powiodła się",
        # ── Dutch ──
        "captcha onjuist", "verificatie mislukt",
        # ── Thai ──
        "รหัสยืนยันไม่ถูกต้อง",
        # ── Vietnamese ──
        "mã xác nhận không đúng", "xác minh thất bại",
        # ── Indonesian ──
        "kode verifikasi salah", "verifikasi gagal",
    ],
}

# CSS selectors commonly used for error message containers across login pages
_ERROR_CSS_SELECTORS = {
    "invalid_credentials": [
        "div.alert-danger", "div.alert-error", "div.alert-warning",
        "div.error", "div.error-message", "div.error-msg",
        "div.login-error", "div.signin-error", "div.auth-error",
        "span.error", "span.error-message", "span.error-msg",
        "p.error", "p.error-message", "p.error-msg",
        "div[role='alert']", "div[role='status']",
        "div.notification-error", "div.notification--error",
        "div.message-error", "div.msg-error",
        "div.form-error", "div.form-error-message",
        "div.field-error", "div.field-validation-error",
        "div.validation-error", "div.validation-message",
        "div.flash-error", "div.flash--error",
        "div.toast-error", "div.toast--error",
        "div.banner-error", "div.banner--error",
        "span.field-error", "span.field-validation-error",
        "span.help-block", "span.help-inline",
        "label.error", "label.error-message",
        "div.invalid-feedback", "span.invalid-feedback",
        "div.text-danger", "span.text-danger", "p.text-danger",
        "div.text-error", "span.text-error",
        "div.has-error", "div.is-invalid",
        ".alert.alert-danger", ".alert.alert-error",
        ".notice.notice-error", ".notice--error",
        "[data-testid='error-message']",
        "[data-testid='login-error']",
        "[data-testid='auth-error']",
        "[data-qa='error']",
        "[data-qa='login-error']",
        "div.ant-alert-error",  # Ant Design
        "div.MuiAlert-standardError",  # Material UI
        "div.el-message--error",  # Element UI
        "div.v-alert--error",  # Vuetify
        "div.chakra-alert[data-status='error']",  # Chakra UI
        "#error-message", "#errorMessage", "#error_message",
        "#login-error", "#loginError", "#login_error",
        "#auth-error", "#authError", "#auth_error",
        ".error-container", "#error-container",
    ],
    "captcha_error": [
        "div.captcha-error", "div.captcha-error-message",
        "span.captcha-error", "span.captcha-error-message",
        "div.recaptcha-error", "div.hcaptcha-error",
        "div.g-recaptcha-error",
        "div.captcha-warning", "div.captcha-alert",
        "div.challenge-error",
        "#captcha-error", "#captchaError", "#captcha_error",
        "#rc-anchor-alert",  # reCAPTCHA
        ".rc-anchor-error-msg",  # reCAPTCHA
        ".rc-anchor-error-message",  # reCAPTCHA
        "div[data-testid='captcha-error']",
        "div[data-qa='captcha-error']",
        # General error containers also used for captcha
        "div.alert-danger", "div.alert-error",
        "div[role='alert']",
    ],
}


# ── Corpus normalisation ─────────────────────────────────────────────────────
# Both matchers compare case-insensitively (Python: ``pattern.lower() in
# text.lower()``; Rust: ``lowered.contains(candidate.to_lowercase())``), so a
# case variant is dead weight in every probe pass and an exact repeat is pure
# duplication. Ordering is preserved: earlier entries are the more specific
# selectors and stay first.

def _dedupe_case_insensitive(values):
    """Return ``values`` with case-insensitive duplicates removed, order kept."""
    seen = set()
    unique = []
    for value in values:
        key = value.casefold()
        if key in seen:
            continue
        seen.add(key)
        unique.append(value)
    return unique


for _corpus in (_HEURISTIC_SELECTORS, _ERROR_TEXT_PATTERNS, _ERROR_CSS_SELECTORS):
    for _kind, _entries in list(_corpus.items()):
        _corpus[_kind] = _dedupe_case_insensitive(_entries)
del _corpus, _kind, _entries

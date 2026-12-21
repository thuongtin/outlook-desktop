use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtpPriority {
    High,
    Normal,
}

impl OtpPriority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Normal => "normal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtpResult {
    pub priority: OtpPriority,
    pub code: Option<String>,
    pub confident: bool,
}

/// Lowercases and strips combining diacritics (including Vietnamese `đ` -> `d`),
/// matching the Worker's `src/fold.ts` behavior for multilingual OTP and search folding.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == 'đ' || ch == 'Đ' {
            out.push('d');
        } else {
            let mut nfd = ch.nfd();
            if let Some(base) = nfd.next() {
                for lc in base.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

/// Folded search key matching the Worker's `searchKey(...)`.
pub fn search_key(parts: &[&str]) -> String {
    let joined = parts.join(" ");
    let nfc: String = joined.nfc().collect();
    fold(&nfc).split_whitespace().collect::<Vec<_>>().join(" ")
}

const EN_SUBJECT_KEYWORDS: &str = concat!(
    r"otp|passcode|pass code|code|verification|verify|verifying|one[- ]time|2fa|two[- ]factor|mfa|security code|sign[- ]?in|log[- ]?in|login|magic link|confirm your email|password reset|reset your password|ma xac|ma otp|ma dang nhap|ma bao mat|ma kich hoat|xac minh|xac thuc|dang nhap|dat lai mat khau",
    r"|iniciar sesion|inicio de sesion|iniciar sessao|codigo de (?:verificacion|confirmacion|seguridad|acceso|verificacao|confirmacao|seguranca)|verificacion|verificacao|confirma(?:r)? (?:el|tu) (?:correo|email)|restablec\w+ (?:tu |la )?contrasena|code de (?:verification|confirmation|securite|connexion)|se connecter|connexion|bestatigungscode|verifizierungscode|anmelden|codice di (?:verifica|conferma|sicurezza|accesso)|accedi"
);

static SUBJECT_KEYWORDS_RE: LazyLock<Regex> = LazyLock::new(|| {
    let jp = [
        "認証",
        "確認コード",
        "検証コード",
        "セキュリティコード",
        "ワンタイム",
        "ログイン",
        "本人確認",
        "パスワードのリセット",
        "パスワードを再設定",
    ]
    .iter()
    .map(|s| fold(s))
    .collect::<Vec<_>>()
    .join("|");
    Regex::new(&format!(r"\b(?:{EN_SUBJECT_KEYWORDS})\b|{jp}")).expect("subject regex")
});

static STRONG_SUBJECT_KEYWORDS_RE: LazyLock<Regex> = LazyLock::new(|| {
    let en = EN_SUBJECT_KEYWORDS.replace("|code|", "|");
    let jp = [
        "認証",
        "確認コード",
        "検証コード",
        "セキュリティコード",
        "ワンタイム",
        "ログイン",
        "本人確認",
        "パスワードのリセット",
        "パスワードを再設定",
    ]
    .iter()
    .map(|s| fold(s))
    .collect::<Vec<_>>()
    .join("|");
    Regex::new(&format!(r"\b(?:{en})\b|{jp}")).expect("strong subject regex")
});

static CODE_PHRASES_RE: LazyLock<Regex> = LazyLock::new(|| {
    let jp_phrase = [
        "認証",
        "確認",
        "検証",
        "セキュリティ",
        "ワンタイム",
        "ログイン",
    ]
    .iter()
    .map(|s| fold(s))
    .collect::<Vec<_>>()
    .join("|");
    let jp_code = fold("コード");
    let pattern = [
        r"\b(?:verification|confirmation|security|login|log-in|log in|sign[- ]?in|access|authentication|auth|one[- ]time|2fa|mfa|temporary|activation|reset|single[- ]use|otp)\s+(?:code|pin|passcode|password)".to_owned(),
        r"\b(?:otp|passcode|pin)\b".to_owned(),
        r"\byour\s+(?:\w+\s+)?code\b".to_owned(),
        r"\b(?:enter|use|type|input)\s+(?:this|the following|the|your)?\s*(?:\w+\s+)?code\b".to_owned(),
        r"\bcode\s*(?:is\b|[:：])".to_owned(),
        format!(r"(?:{jp_phrase})\s*{jp_code}"),
        r"\bma\s+(?:xac\s+(?:minh|thuc|nhan)|otp|dang\s+nhap|bao\s+mat|kich\s+hoat|cua\s+ban|giao\s+dich)".to_owned(),
        r"\bcodigo\s+de\s+(?:verificacion|confirmacion|inicio\s+de\s+sesion|seguridad|acceso|verificacao|confirmacao|seguranca)".to_owned(),
        r"\b(?:tu|su|seu|sua|el|o)\s+codigo\s+(?:es|e)\b".to_owned(),
        r"\bcode\s+de\s+(?:verification|confirmation|securite|connexion)".to_owned(),
        r"\b(?:bestatigungs|verifizierungs|sicherheits|einmal)code\b".to_owned(),
        r"\bcodice\s+(?:di\s+)?(?:verifica|conferma|sicurezza|accesso)".to_owned(),
    ]
    .join("|");
    Regex::new(&pattern).expect("code phrases regex")
});

static LINKS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b(?:https?://|www\.)[^\s<>"]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+"#,
    )
    .expect("links regex")
});

static DIGITS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d{3,4}[ -]\d{3,4}|\d{4,8}").expect("digits regex"));
static ALNUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Z0-9]{5,10}").expect("alnum regex"));
static NOT_CODE_BEFORE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\b(?:hotline|tel|phone|call|fax|mobile|sdt|goi|lien he|dien thoai|zip|postal|p\.?o\.? box|box|suite|ste|no|so|order|don hang|invoice|hoa don|account|tai khoan|ref|id|usd|vnd|copyright)|[$€£©]|\(\d{2,4}\))\s*[:.#]?\s*$")
        .expect("not code before regex")
});
static US_STATE_ZIP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z]{2},?\s+$").expect("zip regex"));
static STREET_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s+(?:[A-Z][\w'.-]*\s+){1,3}(?:Street|St|Avenue|Ave|Road|Rd|Boulevard|Blvd|Way|Drive|Dr|Lane|Ln|Parkway|Pkwy|Place|Pl|Court|Ct|Square|Sq|Plaza|Highway|Hwy)\b")
        .expect("street regex")
});
static MARKETING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"promo|discount|coupon|voucher|referral|invite|gift|sale|khuyen mai|giam gia|uu dai",
    )
    .expect("marketing regex")
});
static MARKETING_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^.{0,30}?(?:\d\s*%|\boff\b|checkout|free shipping|discount|khuyen mai|giam gia|uu dai)",
    )
    .expect("marketing after regex")
});
static NOT_CODE_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:vnd|usd|d\b|dong|\$|€|%|k\b|tr\b|trieu)").expect("not code after regex")
});
static YEAR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:19|20)\d\d$").expect("year"));

const PHRASE_WINDOW: usize = 80;
const SCAN_CHARS: usize = 4_000;
const LONE_SCAN_CHARS: usize = 1_500;

pub fn sign_in_subject(subject: &str) -> bool {
    let nfc: String = subject.nfc().collect();
    STRONG_SUBJECT_KEYWORDS_RE.is_match(&fold(&nfc))
}

pub fn detect_otp(subject: &str, body: &str) -> OtpResult {
    let subject_text: String = subject.nfc().collect();
    let subject_hit = SUBJECT_KEYWORDS_RE.is_match(&fold(&subject_text));
    let body_text: String = body.nfc().take(SCAN_CHARS).collect();

    let code = (if subject_hit {
        best_of(&scan(&subject_text, true))
    } else {
        None
    })
    .or_else(|| best_of(&scan(&body_text, false)));

    if let Some(code) = code {
        return OtpResult {
            priority: OtpPriority::High,
            code: Some(code),
            confident: true,
        };
    }

    let lone_slice: String = body_text.chars().take(LONE_SCAN_CHARS).collect();
    let guess = if subject_hit {
        lone(&scan(&lone_slice, true))
    } else {
        None
    };
    if let Some(code) = guess {
        return OtpResult {
            priority: OtpPriority::High,
            code: Some(code),
            confident: false,
        };
    }

    OtpResult {
        priority: if subject_hit {
            OtpPriority::High
        } else {
            OtpPriority::Normal
        },
        code: None,
        confident: false,
    }
}

struct Candidate {
    code: String,
    score: isize,
    index: usize,
}

fn char_index_of(s: &str, byte_offset: usize) -> usize {
    s[..byte_offset].chars().count()
}

fn slice_chars(s: &str, start_char: usize, end_char: usize) -> String {
    s.chars()
        .skip(start_char)
        .take(end_char.saturating_sub(start_char))
        .collect()
}

fn is_bad_left(prev: Option<char>, prev2: Option<char>) -> bool {
    if let Some(c) = prev {
        if c.is_alphanumeric() || matches!(c, '#' | '$' | '€' | '£' | '¥' | '₫' | '+' | '_') {
            return true;
        }
        if matches!(c, '.' | ',' | '/' | ':' | ' ' | '-')
            && prev2.is_some_and(|p| p.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn is_bad_right(next: Option<char>, next2: Option<char>) -> bool {
    if let Some(c) = next {
        if c.is_alphanumeric() || matches!(c, '%' | '₫' | '$' | '€' | '_') {
            return true;
        }
        if matches!(c, '.' | ',' | '/' | ':' | ' ' | '-')
            && next2.is_some_and(|n| n.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn scan(input: &str, is_subject: bool) -> Vec<Candidate> {
    let original = LINKS_RE.replace_all(input, |caps: &regex::Captures<'_>| {
        " ".repeat(caps[0].chars().count())
    });
    let text = fold(&original);
    let orig_chars: Vec<char> = original.chars().collect();
    let text_chars_len = text.chars().count();

    let mut phrase_ends = Vec::new();
    for m in CODE_PHRASES_RE.find_iter(&text) {
        let start_c = char_index_of(&text, m.start());
        let end_c = char_index_of(&text, m.end());
        let window = slice_chars(&text, start_c.saturating_sub(16), end_c);
        if MARKETING_RE.is_match(&window) {
            continue;
        }
        phrase_ends.push(end_c);
    }

    let distance = |index: usize| -> Option<usize> {
        phrase_ends
            .iter()
            .filter(|&&end| end <= index)
            .map(|&end| index - end)
            .min()
    };

    let mut candidates = Vec::new();

    for m in DIGITS_RE.find_iter(&original) {
        let start_c = char_index_of(&original, m.start());
        let end_c = char_index_of(&original, m.end());
        let prev = start_c
            .checked_sub(1)
            .and_then(|i| orig_chars.get(i))
            .copied();
        let prev2 = start_c
            .checked_sub(2)
            .and_then(|i| orig_chars.get(i))
            .copied();
        let next = orig_chars.get(end_c).copied();
        let next2 = orig_chars.get(end_c + 1).copied();
        if is_bad_left(prev, prev2) || is_bad_right(next, next2) {
            continue;
        }

        let code: String = m.as_str().chars().filter(|c| c.is_ascii_digit()).collect();
        if !(4..=8).contains(&code.len()) {
            continue;
        }
        let gap = distance(start_c);
        let near = gap.is_some_and(|g| g <= PHRASE_WINDOW);
        if !is_subject && !near {
            continue;
        }
        if YEAR_RE.is_match(&code) && !gap.is_some_and(|g| g <= 20) {
            continue;
        }
        let before = slice_chars(&text, start_c.saturating_sub(24), start_c);
        let after = slice_chars(&text, end_c, (end_c + 8).min(text_chars_len));
        let after_mkt = slice_chars(&text, end_c, (end_c + 40).min(text_chars_len));
        if MARKETING_AFTER_RE.is_match(&after_mkt) {
            continue;
        }
        let zip_ctx = slice_chars(&original, start_c.saturating_sub(8), start_c);
        let street_ctx = slice_chars(&original, end_c, (end_c + 48).min(orig_chars.len()));
        let zip = code.len() == 5 && US_STATE_ZIP_RE.is_match(&zip_ctx);
        let street = STREET_AFTER_RE.is_match(&street_ctx);
        if !gap.is_some_and(|g| g <= 3)
            && (zip
                || street
                || NOT_CODE_BEFORE_RE.is_match(&before)
                || NOT_CODE_AFTER_RE.is_match(&after))
        {
            continue;
        }
        let base_score = match gap {
            Some(g) if g <= PHRASE_WINDOW => 200 - g as isize,
            _ => 50,
        };
        let bonus = if code.len() == 6 { 10 } else { 0 };
        candidates.push(Candidate {
            code,
            score: base_score + bonus,
            index: start_c,
        });
    }

    for m in ALNUM_RE.find_iter(&original) {
        let s = m.as_str();
        if !(s.chars().any(|c| c.is_ascii_digit()) && s.chars().any(|c| c.is_ascii_uppercase())) {
            continue;
        }
        let start_c = char_index_of(&original, m.start());
        let end_c = char_index_of(&original, m.end());
        let prev = start_c
            .checked_sub(1)
            .and_then(|i| orig_chars.get(i))
            .copied();
        let next = orig_chars.get(end_c).copied();
        if prev.is_some_and(char::is_alphanumeric) || next.is_some_and(char::is_alphanumeric) {
            continue;
        }
        let Some(g) = distance(start_c) else {
            continue;
        };
        if g > 20 {
            continue;
        }
        let after_mkt = slice_chars(&text, end_c, (end_c + 40).min(text_chars_len));
        if MARKETING_AFTER_RE.is_match(&after_mkt) {
            continue;
        }
        candidates.push(Candidate {
            code: s.to_owned(),
            score: 150 - g as isize,
            index: start_c,
        });
    }

    candidates
}

fn lone(candidates: &[Candidate]) -> Option<String> {
    let unique: HashSet<&str> = candidates.iter().map(|c| c.code.as_str()).collect();
    if unique.len() == 1 {
        candidates.first().map(|c| c.code.clone())
    } else {
        None
    }
}

fn best_of(candidates: &[Candidate]) -> Option<String> {
    candidates
        .iter()
        .max_by(|a, b| a.score.cmp(&b.score).then_with(|| b.index.cmp(&a.index)))
        .map(|c| c.code.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_english_vietnamese_japanese_and_spanish_otps() {
        let en = detect_otp(
            "Your Microsoft single-use code",
            "Use verification code 854610 to sign in.",
        );
        assert_eq!(en.code.as_deref(), Some("854610"));
        assert_eq!(en.priority, OtpPriority::High);

        let vi = detect_otp(
            "Mã xác minh tài khoản",
            "Mã xác minh của bạn là: 492 018. Không chia sẻ.",
        );
        assert_eq!(vi.code.as_deref(), Some("492018"));

        let jp = detect_otp(
            "認証コードのお知らせ",
            "確認コード 502026 を入力してください",
        );
        assert_eq!(jp.code.as_deref(), Some("502026"));

        let es = detect_otp(
            "Código de confirmación",
            "Tu código de confirmación es 457195",
        );
        assert_eq!(es.code.as_deref(), Some("457195"));
    }

    #[test]
    fn ignores_promo_codes_zip_codes_and_prices() {
        let promo = detect_otp(
            "Weekend Sale",
            "Use promo code 502026 for 20% off at checkout!",
        );
        assert_eq!(promo.code, None);
        assert_eq!(promo.priority, OtpPriority::Normal);

        let zip = detect_otp("Your invoice", "Menlo Park, CA 94025 Order #123456 $9999");
        assert_eq!(zip.code, None);
    }

    #[test]
    fn fold_handles_vietnamese_diacritics() {
        assert_eq!(fold("Đăng Nhập Mã Xác Minh"), "dang nhap ma xac minh");
        assert_eq!(search_key(&["Tiếng", "Việt", "Đẹp"]), "tieng viet dep");
    }
}

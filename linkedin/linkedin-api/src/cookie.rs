//! Validation and Set-Cookie formatting for cookies imported from a browser
//! cookies file.
//!
//! The cookies file is untrusted input: a malformed name or value could
//! otherwise inject extra attributes into the Set-Cookie string.

/// One name/value pair from a browser cookies file.
pub(crate) struct BrowserCookie<'a> {
    pub(crate) name: &'a str,
    pub(crate) value: &'a str,
}

impl BrowserCookie<'_> {
    /// Whether this cookie may be added to the jar.
    ///
    /// Skips the session cookies, names that fail [`Self::has_valid_name`],
    /// and values that fail [`Self::has_valid_value`].
    pub(crate) fn is_importable(&self) -> bool {
        !self.is_session_cookie() && self.has_valid_name() && self.has_valid_value()
    }

    /// `JSESSIONID` and `li_at` are set by `LinkedInClient::build`; a browser
    /// cookies file must not add them a second time.
    fn is_session_cookie(&self) -> bool {
        matches!(self.name, "JSESSIONID" | "li_at")
    }

    /// Validate the name against a conservative whitelist.
    ///
    /// Accepts only `[A-Za-z0-9_-]+`. Real LinkedIn cookies use this character
    /// set; the stricter rule than RFC 6265 keeps us from accepting names with
    /// punctuation that could change meaning (semicolons split attributes,
    /// equals signs split name/value, control characters could inject CRLF).
    fn has_valid_name(&self) -> bool {
        !self.name.is_empty()
            && self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }

    /// Rejects `"` and ASCII control characters (including CR, LF, NUL and
    /// DEL). [`Self::set_cookie_str`] wraps values containing `;`, `,` or a
    /// space in double quotes, so a `"` inside the value would close the
    /// quoted string early: `a"; Domain=x` would then add a `Domain`
    /// attribute of its own.
    fn has_valid_value(&self) -> bool {
        !self
            .value
            .bytes()
            .any(|b| b == b'"' || b.is_ascii_control())
    }

    /// Build the Set-Cookie string. Values containing `;`, `,` or a space
    /// are wrapped in double quotes.
    pub(crate) fn set_cookie_str(&self) -> String {
        const ATTRS: &str = "Domain=.linkedin.com; Path=/; Secure";
        let (name, value) = (self.name, self.value);
        if value.contains([';', ',', ' ']) {
            format!("{name}=\"{value}\"; {ATTRS}")
        } else {
            format!("{name}={value}; {ATTRS}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> BrowserCookie<'_> {
        BrowserCookie { name, value: "v" }
    }

    fn valued(value: &str) -> BrowserCookie<'_> {
        BrowserCookie { name: "c", value }
    }

    #[test]
    fn name_accepts_real_linkedin_names() {
        for name in [
            "bcookie",
            "bscookie",
            "lidc",
            "li_gc",
            "li_mc",
            "li_sugr",
            "JSESSIONID",
            "UserMatchHistory",
            "li-x-li-token-12",
        ] {
            assert!(named(name).has_valid_name(), "must accept: {name}");
        }
    }

    #[test]
    fn name_rejects_injection_attempts() {
        let rejected = [
            "",
            "bad name",
            "bad;Path=/",
            "bad=value",
            "bad,more",
            "bad\nname",
            "bad\rname",
            "bad\tname",
            "li_at\0",
            "name.with.dots",
            "name/slash",
            "name\"quote",
        ];
        for name in rejected {
            assert!(
                !named(name).has_valid_name(),
                "must reject: {:?}",
                name.escape_debug().to_string()
            );
        }
    }

    #[test]
    fn value_accepts_real_linkedin_values() {
        for value in [
            "",
            "v=2&abc123",
            "1:1:1:abc",
            "AQEDAR-xyz_123%3D%3D",
            "a; b, c d",
        ] {
            assert!(valued(value).has_valid_value(), "must accept: {value}");
        }
    }

    #[test]
    fn value_rejects_quotes_and_control_chars() {
        for value in [
            "a\"; Domain=x",
            "\"",
            "line\r\nSet-Cookie: x=y",
            "nul\0",
            "tab\there",
            "del\x7f",
        ] {
            assert!(
                !valued(value).has_valid_value(),
                "must reject: {:?}",
                value.escape_debug().to_string()
            );
        }
    }

    #[test]
    fn session_cookies_are_not_importable() {
        assert!(!named("JSESSIONID").is_importable());
        assert!(!named("li_at").is_importable());
        assert!(named("bcookie").is_importable());
    }

    #[test]
    fn set_cookie_str_quotes_values_with_separators() {
        assert_eq!(
            valued("a b").set_cookie_str(),
            "c=\"a b\"; Domain=.linkedin.com; Path=/; Secure"
        );
        assert_eq!(
            valued("plain").set_cookie_str(),
            "c=plain; Domain=.linkedin.com; Path=/; Secure"
        );
    }
}

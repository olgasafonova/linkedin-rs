//! `li feed react`, `li feed comment` and `li feed post` refuse with exit code 4
//! (input error).
//!
//! These tests run the real program, because the exit code is what a script
//! sees. The home folder is an empty one, so there is no login: a command that
//! stopped refusing would end with "no session found" and never reach LinkedIn.

#[cfg(test)]
mod tests {
    use std::process::Command;

    /// Exit code and error output of `li feed <args>` without a login.
    fn li_feed(args: &[&str]) -> (Option<i32>, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_li"))
            .arg("feed")
            .args(args)
            .env_clear()
            .env("HOME", env!("CARGO_TARGET_TMPDIR"))
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }

    #[test]
    fn react_without_yes_is_an_input_error() {
        let post = "urn:li:activity:7000000000000000001";
        let (code, message) = li_feed(&["react", post, "--type", "praise"]);
        assert_eq!(code, Some(4), "{message}");
        assert_eq!(
            message,
            "error: this will place a REAL PRAISE reaction visible to the post's author. \
             Pass --yes to confirm.\n"
        );
    }

    #[test]
    fn comment_without_yes_is_an_input_error() {
        let post = "urn:li:activity:7000000000000000001";
        let (code, message) = li_feed(&["comment", post, "Hello"]);
        assert_eq!(code, Some(4), "{message}");
        assert_eq!(
            message,
            "error: this will create a REAL COMMENT on a LinkedIn post. \
             Pass --yes to confirm.\n"
        );
    }

    #[test]
    fn post_without_yes_shows_the_post_and_is_an_input_error() {
        let (code, message) = li_feed(&["post", "Hello", "--visibility", "connections_only"]);
        assert_eq!(code, Some(4), "{message}");
        assert!(
            message.contains("  Visibility: CONNECTIONS_ONLY\n  Text: Hello\n"),
            "{message}"
        );
        assert!(
            message.ends_with("error: post not confirmed (use --yes to publish)\n"),
            "{message}"
        );
    }

    #[test]
    fn post_with_a_wrong_visibility_is_an_input_error() {
        let (code, message) = li_feed(&["post", "Hello", "--visibility", "friends"]);
        assert_eq!(code, Some(4), "{message}");
        assert_eq!(
            message,
            "error: invalid visibility 'friends'. Must be ANYONE or CONNECTIONS_ONLY\n"
        );
    }
}

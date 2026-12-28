//! The console's address as typed at the field (D-293-1, step 1): what is kept is the origin.

/// The origin of what was typed: trimmed, `https://` when no scheme is given, and with any
/// path, query or fragment dropped. `Err` is the line the field shows.
pub(crate) fn origin(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Type the console's address");
    }
    let rest = match typed.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        // Sign-in works only on the console's own https address.
        Some(_) => return Err("The address must start with https"),
        None => typed,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // An origin holds no sign-in: anything up to the last `@` is dropped.
    let authority = authority.rsplit('@').next().unwrap_or("");
    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return Err("That is not an address");
    }
    Ok(format!("https://{}", authority.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::origin;

    #[test]
    fn no_scheme_is_read_as_https() {
        assert_eq!(
            origin("  yard.example.ts.net:8443 "),
            Ok("https://yard.example.ts.net:8443".into())
        );
    }

    #[test]
    fn https_is_kept_and_the_host_lowercased() {
        assert_eq!(
            origin("HTTPS://Yard.Example.ts.net"),
            Ok("https://yard.example.ts.net".into())
        );
    }

    #[test]
    fn http_and_other_schemes_are_refused() {
        assert_eq!(
            origin("http://yard.example.ts.net"),
            Err("The address must start with https")
        );
        assert_eq!(
            origin("HTTP://yard.example.ts.net"),
            Err("The address must start with https")
        );
        assert_eq!(
            origin("ftp://yard.example.ts.net"),
            Err("The address must start with https")
        );
    }

    #[test]
    fn path_query_and_fragment_are_dropped() {
        assert_eq!(
            origin("https://yard.example.ts.net:8443/t/12?x=1#p3"),
            Ok("https://yard.example.ts.net:8443".into())
        );
        assert_eq!(
            origin("yard.example.ts.net?x"),
            Ok("https://yard.example.ts.net".into())
        );
        assert_eq!(
            origin("yard.example.ts.net#top"),
            Ok("https://yard.example.ts.net".into())
        );
    }

    #[test]
    fn a_sign_in_in_the_address_is_dropped() {
        assert_eq!(
            origin("https://User:PaSs@Yard.Example.ts.net:8443/t/1"),
            Ok("https://yard.example.ts.net:8443".into())
        );
        assert_eq!(
            origin("user@yard.example.ts.net"),
            Ok("https://yard.example.ts.net".into())
        );
        assert_eq!(origin("https://user:pw@/x"), Err("That is not an address"));
    }

    #[test]
    fn nothing_typed_is_refused() {
        assert_eq!(origin("   "), Err("Type the console's address"));
        assert_eq!(origin("https:///path"), Err("That is not an address"));
        assert_eq!(origin("yard example"), Err("That is not an address"));
    }
}

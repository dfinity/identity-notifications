//! One origin per canister, whichever gateway domain reached it.
//!
//! Internet Identity maps a canister's `icp0.io` and `icp.net` origins onto
//! `ic0.app` before it derives anything from them, so that a principal does not
//! depend on the domain the user arrived through. That is the spelling it signs
//! into the caller info a content pull carries, so the configured origin is
//! compared in the same spelling.

const SCHEME: &str = "https://";

/// The gateway domains Internet Identity maps onto [`CANONICAL_DOMAIN`].
const REMAPPED_DOMAINS: &[&str] = &[".icp0.io", ".icp.net"];

/// The gateway domain Internet Identity keys an origin by.
const CANONICAL_DOMAIN: &str = ".ic0.app";

/// The suffix of a canister's raw gateway subdomain, kept as it is.
const RAW_SUFFIX: &str = ".raw";

/// An origin as Internet Identity spells it: `https://<subdomain>.icp0.io` and
/// `https://<subdomain>.icp.net` become `https://<subdomain>.ic0.app`, where the
/// subdomain is ASCII letters, digits, `_` and `-`, optionally followed by
/// `.raw`. Anything else, such as a custom domain or localhost, stands as it is.
pub fn canonicalize_origin(origin: &str) -> String {
    let Some(rest) = origin.strip_prefix(SCHEME) else {
        return origin.to_string();
    };
    let Some(subdomain) = REMAPPED_DOMAINS
        .iter()
        .find_map(|domain| rest.strip_suffix(domain))
    else {
        return origin.to_string();
    };

    let name = subdomain.strip_suffix(RAW_SUFFIX).unwrap_or(subdomain);
    let is_canister_name = !name.is_empty()
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        });
    if !is_canister_name {
        return origin.to_string();
    }

    format!("{SCHEME}{subdomain}{CANONICAL_DOMAIN}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_canister_is_one_origin_on_every_gateway_domain() {
        let canonical = "https://vt36r-2qaaa-aaaad-aad5a-cai.ic0.app";
        for origin in [
            "https://vt36r-2qaaa-aaaad-aad5a-cai.ic0.app",
            "https://vt36r-2qaaa-aaaad-aad5a-cai.icp0.io",
            "https://vt36r-2qaaa-aaaad-aad5a-cai.icp.net",
        ] {
            assert_eq!(canonicalize_origin(origin), canonical, "{origin}");
        }
    }

    #[test]
    fn a_raw_subdomain_keeps_its_raw_label() {
        assert_eq!(
            canonicalize_origin("https://foo.raw.icp0.io"),
            "https://foo.raw.ic0.app"
        );
        assert_eq!(
            canonicalize_origin("https://foo.raw.icp.net"),
            "https://foo.raw.ic0.app"
        );
    }

    #[test]
    fn a_subdomain_may_hold_underscores_and_hyphens() {
        assert_eq!(
            canonicalize_origin("https://my-app_1.icp0.io"),
            "https://my-app_1.ic0.app"
        );
        assert_eq!(
            canonicalize_origin("https://my-app_1.icp.net"),
            "https://my-app_1.ic0.app"
        );
    }

    #[test]
    fn anything_that_is_no_gateway_origin_stands_as_it_is() {
        for origin in [
            "https://chat.example.com",
            "https://example.icp0.io.evil.com",
            "http://vt36r-2qaaa-aaaad-aad5a-cai.icp0.io",
            "http://foo.icp.net",
            "https://.icp0.io",
            "https://.raw.icp0.io",
            "https://a.b.icp0.io",
            "https://a.b.icp.net",
            "https://a.b.ic0.app",
            "http://127.0.0.1:4943",
        ] {
            assert_eq!(canonicalize_origin(origin), origin, "{origin}");
        }
    }
}

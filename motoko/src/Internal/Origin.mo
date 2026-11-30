import Text "mo:core/Text";

/// One origin per canister, whichever gateway domain reached it.
///
/// Internet Identity maps a canister's `icp0.io` and `icp.net` origins onto
/// `ic0.app` before it derives anything from them, so that a principal does not
/// depend on the domain the user arrived through. That is the spelling it signs
/// into the caller info a content pull carries, so the configured origin is
/// compared in the same spelling.
module {

  let SCHEME : Text = "https://";

  /// The gateway domains Internet Identity maps onto `CANONICAL_DOMAIN`.
  let REMAPPED_DOMAINS : [Text] = [".icp0.io", ".icp.net"];

  /// The gateway domain Internet Identity keys an origin by.
  let CANONICAL_DOMAIN : Text = ".ic0.app";

  /// The suffix of a canister's raw gateway subdomain, kept as it is.
  let RAW_SUFFIX : Text = ".raw";

  /// An origin as Internet Identity spells it: `https://<subdomain>.icp0.io` and
  /// `https://<subdomain>.icp.net` become `https://<subdomain>.ic0.app`, where
  /// the subdomain is ASCII letters, digits, `_` and `-`, optionally followed by
  /// `.raw`. Anything else, such as a custom domain or localhost, stands as it
  /// is.
  public func canonicalizeOrigin(origin : Text) : Text {
    let ?rest = origin.stripStart(#text SCHEME) else return origin;

    for (domain in REMAPPED_DOMAINS.values()) {
      switch (rest.stripEnd(#text domain)) {
        case (?subdomain) {
          let name = switch (subdomain.stripEnd(#text RAW_SUFFIX)) {
            case (?name) name;
            case null subdomain
          };
          if (not isCanisterName(name)) return origin;
          return SCHEME # subdomain # CANONICAL_DOMAIN
        };
        case null {}
      }
    };

    origin
  };

  func isCanisterName(name : Text) : Bool {
    if (name == "") return false;
    for (character in name.chars()) {
      let isAllowed = (character >= 'a' and character <= 'z') or (character >= 'A' and character <= 'Z') or (character >= '0' and character <= '9') or character == '_' or character == '-';
      if (not isAllowed) return false
    };
    true
  }
}

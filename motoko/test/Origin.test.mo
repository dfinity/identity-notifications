import Origin "../src/Internal/Origin";

// A canister is one origin on every gateway domain.
do {
  let canonical = "https://vt36r-2qaaa-aaaad-aad5a-cai.ic0.app";
  assert Origin.canonicalizeOrigin("https://vt36r-2qaaa-aaaad-aad5a-cai.ic0.app") == canonical;
  assert Origin.canonicalizeOrigin("https://vt36r-2qaaa-aaaad-aad5a-cai.icp0.io") == canonical;
  assert Origin.canonicalizeOrigin("https://vt36r-2qaaa-aaaad-aad5a-cai.icp.net") == canonical
};

// A raw subdomain keeps its raw label.
do {
  assert Origin.canonicalizeOrigin("https://foo.raw.icp0.io") == "https://foo.raw.ic0.app";
  assert Origin.canonicalizeOrigin("https://foo.raw.icp.net") == "https://foo.raw.ic0.app"
};

// A subdomain may hold underscores and hyphens.
do {
  assert Origin.canonicalizeOrigin("https://my-app_1.icp0.io") == "https://my-app_1.ic0.app";
  assert Origin.canonicalizeOrigin("https://my-app_1.icp.net") == "https://my-app_1.ic0.app"
};

// Anything that is no gateway origin stands as it is.
do {
  for (
    origin in [
      "https://chat.example.com",
      "https://example.icp0.io.evil.com",
      "http://vt36r-2qaaa-aaaad-aad5a-cai.icp0.io",
      "http://foo.icp.net",
      "https://.icp0.io",
      "https://.raw.icp0.io",
      "https://a.b.icp0.io",
      "https://a.b.icp.net",
      "https://a.b.ic0.app",
      "http://127.0.0.1:4943"
    ].values()
  ) {
    assert Origin.canonicalizeOrigin(origin) == origin
  }
}

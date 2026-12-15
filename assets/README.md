# Embedded Static Assets

- `scalar-api-reference.js.gz`: Pre-compressed browser standalone bundle (`dist/browser/standalone.js`, trailing `sourceMappingURL` comment removed) from `@scalar/api-reference@1.88.0` (MIT License).
- Embedded into the `testx` binary via `include_bytes!` and served at `GET /docs/scalar.js` so `/docs` works completely offline in air-gapped intranets without external CDN requests.

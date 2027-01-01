These are copies of the repository's existing public test-only fixtures from
`tests/s3_tls/conformance/src/certs`, made by `carrot_test_driver regen_tls`.
The private keys are deliberately non-secret fixture identities, not suitable
for deployment. The native certificate-policy tests embed these copies so
that their dependency checksum includes the inputs.

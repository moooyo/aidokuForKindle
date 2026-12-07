# Aidoku for Kindle

Native e-ink manga reader for jailbroken Kindle devices built with Rust and Slint.

## Build & verify (on `ssh test-env`)

```sh
sh scripts/check-repo.sh
/opt/kindle-toolchain/ubuntu-run /root/build/aidokuForKindle sh scripts/build-kindle.sh
```

See [packaging/kindle/README.md](packaging/kindle/README.md) and
[packaging/kpm/README.md](packaging/kpm/README.md) for device installation.
Licensed under GPL-3.0-or-later ([LICENSE](LICENSE)).

# Profile collection

Each `*.json` file here is one compatibility profile (format: docs/profiles.md).
The collection is **empty on purpose**: a profile belongs here only after it
has been tested with the real program. Every profile must say in `notes`
which program version, which runtime and what was tested.

Publishing (maintainer):

```sh
scripts/sign-profiles.sh <gpg-key-id>     # validates, bundles, signs into dist/
```

Users then import with:

```sh
winbridge profiles import https://<host>/profiles.json \
    --sig https://<host>/profiles.json.sig --keyring <maintainer-key.gpg>
```

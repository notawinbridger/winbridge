# Compatibility profiles

A profile is a JSON file in `~/.config/winbridge/profiles/`. Profiles are
applied in file-name order to every program they match, and the
application's own settings (from `winbridge configure`) override them.

```json
{
  "name": "Example game: force native d3dx9, show DXVK HUD",
  "exe_name": "game.exe",
  "sha256": null,
  "settings": {
    "runtime": null,
    "env": { "DXVK_HUD": "fps" },
    "dll_overrides": { "d3dx9_43": "n,b" },
    "args": ["-windowed"],
    "sandbox": null
  },
  "notes": "why this profile exists"
}
```

- Matching: by `exe_name` (case-insensitive file name) or by exact `sha256`
  (lowercase hex of the file).
- `dll_overrides` modes:
  - `n`: native only
  - `b`: built-in only
  - `n,b` or `b,n`: both, tried in that order
  - `""`: disable the DLL
- `runtime`: a runtime ID from `winbridge runtimes`. Leave it `null` for
  automatic selection.
- Invalid DLL names or environment keys make every launch fail with an error
  naming the profile file, so a broken profile is never applied silently.

The log of each run lists which profiles were applied.

## Managing profiles

```sh
winbridge profiles list
winbridge profiles add my-profile.json        # a single profile, or a JSON list of profiles
winbridge profiles match ~/Games/game.exe     # which profiles would apply
winbridge profiles remove "Example game"
```

Importing from a URL (or a local file) always needs verification:

```sh
winbridge profiles import https://example.org/profiles.json --sha256 <64 hex>
winbridge profiles import https://example.org/profiles.json \
    --sig https://example.org/profiles.json.sig --keyring publisher.gpg
```

`publisher.gpg` is a binary keyring holding the publisher's key
(`gpg --export <KEY> > publisher.gpg`). WinBridge ships no profiles of its own.

# Exclude managed package directories from portable stations.json mode

When `--stations` is omitted, `resolve_default_stations_path` (`src/stations.rs`) uses a `stations.json` beside the executable only if the executable is not inside a managed package directory (`\microsoft\winget\packages\`, `\cellar\`, `\nix\store\`), falling back to the OS per-user config directory. Package managers replace or wipe versioned install folders on upgrade, which would silently erase user stations and preferences if portable mode triggered there.

## Considered Options

- **Always use `stations.json` beside the executable**: works for manual `.zip`/`.tar.gz` extractions, but loses user edits on `winget upgrade` and `brew upgrade`.
- **Always use the OS config directory**: breaks portable USB/folder usage where users drop a custom `stations.json` next to the binary.

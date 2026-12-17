# clam-bsky

Bluesky applet for ClamOS. The repository builds a self-contained hishell
bundle, `Bluesky/`, packaged as `Bluesky.tar.gz` for the Seashore Clam
catalogue.

## Build

The applet links ClamOS's shared Skia library and builds against the ClamOS
Buildroot cross toolchain:

```sh
CLAMOS_DIR=../ClamOS ./build.sh
```

That writes `dist/Bluesky/` and `dist/Bluesky.tar.gz`. Publish the tarball as
a GitHub release asset named `Bluesky.tar.gz`; the catalogue's
`Applets/bluesky/.directory` points `SourceUrl` at the latest release asset.

```sh
git push -u origin main
gh release create v0.1.0 dist/Bluesky.tar.gz --title "Bluesky 0.1.0"
```

For a manual install, copy `dist/Bluesky/` to `/home/Bluesky/`.

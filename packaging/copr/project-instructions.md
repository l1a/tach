Enable the repository and install:

```
sudo dnf copr enable kentobias/tach
sudo dnf install tach
```

Builds are provided for Fedora 44 and 45 on `x86_64` and `aarch64`.

Run interactively with `tach`, or emit a single warmed JSON snapshot with:

```
tach --json
```

Man page (`man tach`), shell completions for bash, zsh, fish, and nushell, and a desktop entry with hicolor icons are installed with the package.

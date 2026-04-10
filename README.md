# Nix LSP

This is just a POC I made by partially copying the way https://www.vimjoyer.com/flake-nixos works.

try it out by:

```bash
$ nix build
```

or

```bash
$ cargo build --release
```

```lua
vim.lsp.config['vjcustomnixlsp'] = {
  cmd = { '/path/to/build/binary' },
  -- or by using nix
  -- cmd = { 'nix', 'run', 'github:goxore/nix-lsp-test' },
  filetypes = { 'nix' },
  root_markers = { '.git' },
  root_dir = vim.fn.getcwd(),
}
vim.lsp.enable('vjcustomnixlsp')
```

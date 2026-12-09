# orb

A static, client-side document viewer and editor focused on long-term format compatibility, built with a modular Rust core (compiled to WebAssembly) and a React + TypeScript frontend.

See [SPEC.md](./SPEC.md) for the full technical specification.

## Supported Formats (Prototype)

- **PDF (`.pdf`)** — High-fidelity page viewing, selectable text, interactive **AcroForm** and **Dynamic XFA** form editing, freeform **Fill & Overlay** for flat/non-fillable PDFs (text, dates, checkmarks, crosses, dots, whiteout masks) with both editable (incremental-update) and flattened PDF export, and pure-Rust CMS/PKCS#7 + X.509 digital signature verification.
- **Microsoft Word (`.docx` & legacy `.doc`)** — Pure-Rust OOXML and OLE2/CFB MS-DOC decoders into a canonical IR, inline block editing, and clean export to `.docx` or `.md`.
- **Markdown (`.md`)** — CommonMark + GFM viewer and live split-pane editor with `.md` and `.docx` export.

### PDF Form & Fill Support

- **AcroForm PDFs** — Interactive editing directly on rendered PDF pages (text, multiline, comb, password, checkboxes & mutually-exclusive checkbox groups, radio groups, dropdowns, editable comboboxes, and single/multi-select listboxes), including owner-password-restricted forms with an empty open password. Supports **Save Editable PDF** (incremental update preserving original bytes) and **Export Flattened PDF** (baking filled values into page content).
- **Dynamic & Hybrid XFA PDFs** — Hybrid XFA+AcroForm forms edit via AcroForm and strip stale XFA overrides on export. Dynamic XFA-only PDFs (Adobe LiveCycle / AEM Forms) parse embedded XFA `<template>` and `<xfa:datasets>` XML into an interactive form workspace, supporting **Save Editable PDF** (incremental update to `<xfa:datasets>` XML) and **Export Flattened PDF** (rendering a standalone multi-page standard PDF readable in any viewer).
- **Flat / Non-Fillable PDFs (Fill & Overlay)** — Freeform **Fill & Overlay** toolbar on any PDF page (works on flat/scanned PDFs and alongside AcroForms). Click to place **Text**, **Date**, **Checkmark**, **Cross**, **Dot**, or **Whiteout** masks; customize font family (`Sans`/`Serif`/`Mono`), bold, size (`8–48pt`), and ink color (`Black`/`Blue`/`Red`); drag to move, drag corner handle to resize, nudge with arrow keys (`Shift` for 5pt), duplicate, delete, and undo/redo. **Save Editable PDF** appends standard PDF annotations (`/FreeText`, `/Stamp`, `/Square`) with upright `/AP /N` appearance streams and `/OrbOverlay` metadata for lossless re-editing; **Export Flattened PDF** permanently bakes whiteouts and overlays into page content.

## Prerequisites

- Rust toolchain (`cargo`, `rustup`)
- Node.js 22+ and `pnpm`

Install the WASM target, matching `wasm-bindgen-cli` (version must match `wasm-bindgen` in `Cargo.toml`), and web dependencies:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
pnpm --dir web install
```

## Build & Test

### Build WASM Bindings

```sh
cargo build -p orb-wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir web/src/wasm target/wasm32-unknown-unknown/release/orb_wasm.wasm
```

(Also available as `pnpm build:wasm`.)

### Build Static Web App

```sh
# Build the frontend into web/dist/ (requires WASM bindings built above)
pnpm --dir web build

# Or run both WASM and frontend builds together
pnpm build
```

### Run Tests

```sh
# Run Rust workspace tests
cargo test --workspace

# Run frontend tests (including 6-color theme invariant check)
pnpm test
```

### Run Locally

```sh
# Start Vite dev server (after building WASM bindings)
pnpm dev

# Or preview the static production build in web/dist/
pnpm --dir web preview
```

The production output in `web/dist/` is 100% static (relative paths, zero backend server, zero outbound network requests).

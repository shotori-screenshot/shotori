# Shotori RFCs

Install **mdBook 0.5.2**, **D2 0.11.0** and **Node.js 22.12+** with npm.
Make sure `mdbook`, `d2`, `node` and `npm` are on your `PATH`.

From the repository root, install KaTeX once and start the preview.

```sh
npm ci --prefix docs/rfc
mdbook serve docs/rfc
```

Open [localhost:3000](http://localhost:3000/). On subsequent runs, only
`mdbook serve docs/rfc` is needed. For an offline copy, run
`mdbook build docs/rfc` and open `target/rfc/index.html`.

# Nasnet Monitor

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021-DEA584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![React](https://img.shields.io/badge/React-18-61DAFB?logo=react&logoColor=black)](https://react.dev/)
[![TypeScript](https://img.shields.io/badge/TypeScript-strict-3178C6?logo=typescript&logoColor=white)](https://www.typescriptlang.org/)
[![Vite](https://img.shields.io/badge/Vite-5-646CFF?logo=vite&logoColor=white)](https://vitejs.dev/)
[![Tailwind CSS](https://img.shields.io/badge/Tailwind_CSS-3-06B6D4?logo=tailwindcss&logoColor=white)](https://tailwindcss.com/)
[![axum](https://img.shields.io/badge/axum-0.8-DEA584?logo=rust&logoColor=white)](https://github.com/tokio-rs/axum)

A monitoring dashboard for Starlink satellite kits that talks directly to a Starlink dish and router over their (reverse-engineered) gRPC API and presents live telemetry through a polished React dashboard
with a live 3D model of the device.

The project ships as delivers a docker container, so deploying it is just running it on your env with no database or any external services.

---

## Table of contents

- [What it does](#what-it-does)
- [How it works](#how-it-works)
- [Architecture](#architecture)
- [Requirements](#requirements)
- [Quick start](#quick-start)
- [Development](#development)
- [Configuration](#configuration)
- [Contributing](#contributing)
- [License](#license)

---

## What it does

Nasnet Monitor turns your kit's raw gRPC telemetry into a clean, live dashboard. Everything it
shows is **real**, fetched straight from the dish and router and never mocked.

- **Live overview** of the kit's status, headline stats, and a 3D model of the device.
- **Trends over time** for speed, latency, and uptime.
- **Events & outages** recorded by the kit, with the cause of each interruption.
- **Signs of jamming** found in the signal, GPS and outages over time, with a history chart, a list of
  events and notifications in NASNET Panel.
- **On-demand speed tests** measuring download, upload, and latency.
- **Connected devices** on the Wi-Fi network.
- **Obstruction map** showing sky coverage and where the signal is being blocked.
- **Dish alignment** with orientation and aim quality (heading and tilt).
- **Diagnostics** including a raw dish snapshot and radio telemetry.
- **Settings** to manage the kit, network, theme, polling, and device addresses.

## How it works

Starlink dishes and routers expose a private gRPC service, with a single unary method that carries a large `oneof`. Nasnet Monitor:

1. **Discovers the schema live** via gRPC **server reflection** rather than shipping pre-compiled
   protobuf stubs. This means it automatically adapts to whatever firmware version the target
   device is running, so there are no stubs to regenerate when Starlink ships an update.
2. **Exposes a friendly REST API** (`/api/dish/*`) that the frontend calls. Each request can target
   a different device via the `X-Dish-Address` header.
3. **Serves the React SPA** for everything that isn't `/api/`.

The **same endpoints serve two devices**: the **dish** (default `192.168.100.1:9200`) for
telemetry, and the **router** (default `192.168.1.1:9000`) for Wi-Fi client data. They speak the
same reflection API; the frontend just points `X-Dish-Address` at whichever one it needs.

The frontend polls the backend every 5 seconds, transforms the raw device JSON into view models,
and stores the latest snapshot in client state, so every screen reacts to live updates.

## Architecture

```mermaid
flowchart LR
    client["React SPA"]
    server["Rust backend"]
    dish["Starlink dish"]
    router["Starlink router"]

    client -- "HTTP / JSON" --> server
    server -- "gRPC + reflection" --> dish
    server -- "gRPC + reflection" --> router
```

- **Backend:** Rust + [axum](https://github.com/tokio-rs/axum) on tokio, with graceful shutdown
  and the SPA embedded in the binary (gzip-compressed at build time via
  [memory-serve](https://github.com/markpash/memory-serve)). gRPC reflection and dynamic messages
  via [tonic](https://github.com/hyperium/tonic) +
  [`prost-reflect`](https://github.com/andrewhickman/prost-reflect).
- **Frontend:** Vite + React 18 + TypeScript (strict), Tailwind CSS + shadcn/ui (Radix),
  react-three-fiber / three.js for the 3D scene, react-router-dom, Zustand for state.

## Requirements

- **Rust** (stable, via [rustup](https://rustup.rs/))
- **Node.js** 20+ and **npm**
- A reachable Starlink dish and/or router on the network

## Quick start

Clone the repo and run the two apps in separate terminals.

```bash
# 1) Backend (from main/backend): serves the API on :8080
cd main/backend
cargo run

# 2) Frontend (from main): Vite dev server on :5173, proxies /api to :8080
cd main
npm install
npm run dev
```

Open <http://localhost:5173>. The Vite dev server proxies `/api` to the backend on `:8080`, so
the two talk to each other out of the box.

## Development

### Frontend (run from `main/`)

| Command            | What it does                              |
| ------------------ | ----------------------------------------- |
| `npm run dev`      | Start the Vite dev server (`:5173`)       |
| `npm run build`    | Type-check (`tsc -b`) + production build  |
| `npm run preview`  | Preview the production build              |
| `npm run lint`     | ESLint                                    |
| `npm run format`   | Prettier write                            |
| `npm test`         | Run the Vitest suite once                 |
| `npm run test:watch` | Vitest in watch mode                    |

Run a single test: `npx vitest run frontend/src/path/to/file.test.tsx` or
`npx vitest run -t "test name"`.

### Backend (run from `main/backend/`)

| Command                                     | What it does                             |
| ------------------------------------------- | ---------------------------------------- |
| `cargo run`                                 | Run the dev server                       |
| `cargo test`                                | Unit + integration tests                 |
| `cargo clippy --all-targets -- -D warnings` | Lint (quality gate)                      |
| `cargo fmt`                                 | Format                                   |
| `cargo build --release`                     | Optimized single binary with embedded UI |

Run a single test: `cargo test invoke_get_status`.

> The backend can be tested **without a real dish**: an in-process tonic server serves a
> hand-built `Device` descriptor with gRPC reflection enabled, exercising the reflection
> client end-to-end (see `backend/tests/`).

> The release binary embeds whatever is in `backend/dist/`. The Docker build injects the real
> frontend there; local builds embed the committed placeholder page.

## Configuration

The backend reads configuration from environment variables (all optional):

| Variable        | Default              | Description                                        |
| --------------- | -------------------- | -------------------------------------------------- |
| `HOST`          | `0.0.0.0`            | Bind address                                       |
| `PORT`          | `8080`               | HTTP port (must be numeric)                        |
| `ENVIRONMENT`   | `development`        | Environment label                                  |
| `DISH_ADDRESS`  | `192.168.100.1:9200` | Fallback gRPC target when no `X-Dish-Address` sent |
| `BASE_PATH`     | _(empty)_            | Sub-path to serve under, e.g. `/api/plugin/view`         |
| `NASNET_PANEL_URL` | _(empty)_       | NASNET Panel address, set by the panel on install  |
| `NASNET_PANEL_TOKEN` | _(empty)_     | Token for the panel's plugin API, set by the panel |
| `DATA_DIR`      | `/data`              | Folder for the signal history; kept in memory if it can't be written |
| `MONITOR_RETENTION_DAYS` | `7`         | Days the signal history is kept                    |

`BASE_PATH` is read at startup, so the same binary or image can be mounted anywhere behind a reverse
proxy. When set, the API and the SPA are served both under that prefix and at the root, so the proxy
may forward the prefix or strip it; `index.html` always points the browser at the prefix. Unset means
root-mounted. In development, set
`BASE_PATH` for both `npm run dev` and the backend so the dev server proxies to a matching mount.

When the panel sets both `NASNET_PANEL_*` variables, the backend checks the dish at `DISH_ADDRESS`
every 30 seconds and adds a notification to the panel after three failed checks in a row. It is
resolved when the dish answers again. A dish that never answered raises nothing.

### Signs of jamming

The dish does not report jamming itself. The backend looks at the dish at `DISH_ADDRESS` every 30
seconds and compares it with what that dish normally reports:

| Event | Opens when |
| ----- | ---------- |
| `gps-lost` | GPS is not valid, or less than half the usual satellites are in view |
| `low-signal` | The signal does not stand out from the noise under a clear sky |
| `unstable-connection` | At least 3 outages in 15 minutes, an ongoing outage, or 20% ping loss, and more than usual |
| `location-changed` | The dish reports a place more than 10 km from its own (only if it shares its location) |
| `gps-off` | GPS was switched off; listed, but not sent to the panel |

An event opens after 2 minutes and ends after 5 minutes without the sign. It is `info` at first,
`warning` once it lasts 10 minutes or is the third in an hour, and `critical` when several signs are
there at once, which the panel shows as possible jamming. Outages with a known cause, such as an
obstruction or a reboot, are left out, and so is a dish that is starting, stowed or asleep.

Per-request, the gRPC target is chosen by the **`X-Dish-Address`** header (CORS-whitelisted), which
overrides `DISH_ADDRESS`. The frontend uses default ports `9200` (dish) and `9000` (router).

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](./CONTRIBUTING.md) for the development setup,
workflow, and conventions.

## License

[MIT](./LICENSE) © 2026 NASNET Community

---

> **Disclaimer:** This is an independent, fan-made project and is not affiliated with, endorsed by,
> or part of Starlink or SpaceX. "Starlink" and "SpaceX" and any related names, logos, and
> trademarks are the property of their respective owners.

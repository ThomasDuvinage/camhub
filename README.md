# camhub-supervisor

A small Rust daemon that watches for cameras being plugged in or out and starts or stops Docker containers according to a YAML config. It is a Rust take on the hotplug part of the C++ `camhub` project.

## How it works

1. It listens for udev events on the `usb` (USB devices) and `video4linux` (V4L2 capture nodes) subsystems. Cameras already connected at startup are picked up by an initial scan.
2. For each event it looks for the first rule in the config that matches the device.
3. Plug-in: it runs `docker run -d` or `docker compose up -d`.
   Unplug: it runs `docker rm -f` or `docker compose down`.
4. On Ctrl-C it stops everything it started.

Each container or compose project is named `camhub-<rule name>-<serial or short hash>`, so several identical cameras get separate containers.

## Requirements

- Linux with udev and `libudev-dev` (`pkg-config --modversion libudev` should work)
- Rust (edition 2024, a recent stable toolchain)
- Docker, with the `docker compose` plugin if you use compose rules

## Usage

```bash
cargo run -- list                        # show connected cameras and their IDs
cargo run -- run --dry-run               # print docker commands without executing them
cargo run -- run -c config/cameras.yaml  # real run
cargo test                               # unit tests
```

Use `list` to find the `vendor_id`, `product_id` and `serial` values for your config.

## Configuration

See [config/cameras.yaml](config/cameras.yaml). Each entry in `cameras` has a name, a `match` block and exactly one action.

```yaml
cameras:
  - name: realsense_d415
    match:
      connection_type: usb      # usb | v4l2 (optional)
      vendor_id: "8086"         # hex, case-insensitive, "*" = any (default)
      product_id: "0ad3"
      serial: "1234"            # optional
    docker:                     # action 1: docker run
      image: camhub/realsense:latest
      args: ["--device={devnode}", "-p", "8080:8080"]
      env:
        CAMERA_SERIAL: "{serial}"

  - name: webcam
    match: { connection_type: v4l2 }
    compose:                    # action 2: docker compose
      file: ../docker/webcam_docker/docker-compose.yml   # relative to this config file
      env:
        CAMERA_DEVICE: "{devnode}"
```

Rules are checked in order and the first match wins, so put specific rules before wildcard ones.

### Placeholders

These can be used in `args` and `env` values:

| Placeholder    | Value                                              |
| -------------- | -------------------------------------------------- |
| `{devnode}`    | Device node, e.g. `/dev/video0` or `/dev/bus/usb/003/010` |
| `{vendor_id}`  | USB vendor ID                                      |
| `{product_id}` | USB product ID                                     |
| `{serial}`     | Serial number, empty if the device has none        |
| `{name}`       | The rule name                                      |

For `compose` rules, `env` is set as environment variables on the `docker compose` process, so reference them in the compose file as `${CAMERA_DEVICE}`.

## Layout

| File             | Role                                               |
| ---------------- | -------------------------------------------------- |
| `src/main.rs`    | CLI (`run`, `list`) and wiring                     |
| `src/config.rs`  | YAML model, matching rules, tests                  |
| `src/device.rs`  | udev device to `DeviceInfo`                        |
| `src/monitor.rs` | initial scan and the udev event loop               |
| `src/runner.rs`  | starts and stops containers, tracks what is running |

## Known limitations

- A webcam that exposes several capture nodes (for example `/dev/video0` and `/dev/video2`) starts one container per node.
- Linux only, since it relies on udev.
- Docker is driven through the `docker` CLI, not the Docker API.
- Running containers are tracked in memory only. If the supervisor is killed with SIGKILL, its containers keep running.

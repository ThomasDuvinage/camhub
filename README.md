# camhub-supervisor

A small Rust daemon that watches for cameras being plugged in or out and starts or stops Docker containers according to a YAML config. It is a Rust take on the hotplug part of the C++ `camhub` project.

## How it works

1. It listens for udev events on the `usb` (USB devices) and `video4linux` (V4L2 capture nodes) subsystems. Cameras already connected at startup are picked up by an initial scan.
2. For each event it looks for the first rule in the config that matches the device.
3. Plug-in: it creates and starts a container through the Docker Engine API (`docker:` rules, pulling the image if missing), or runs `docker compose up -d` (`compose:` rules).
   Unplug: it force-removes the container, or runs `docker compose down`.
4. Containers only live as long as both the camera and the supervisor do:
   - unplug: that camera's container is stopped and removed;
   - Ctrl-C, `kill` (SIGTERM) or closing the terminal (SIGHUP): everything it started is stopped and removed;
   - crash or `kill -9` (nothing can clean up): the next `run` removes the leftovers, found through the `camhub.managed` container label and the `camhub-*` compose project names. Use `--keep-leftovers` to skip this.

Each container or compose project is named `camhub-<rule name>-<serial or short hash>`, so several identical cameras get separate containers.

## Requirements

- Linux with udev and `libudev-dev` (`pkg-config --modversion libudev` should work)
- Rust (edition 2024, a recent stable toolchain)
- Docker (the daemon socket, or `DOCKER_HOST`), plus the `docker compose` plugin if you use compose rules

## Usage

```bash
cargo run -- list                        # show connected cameras and their IDs
cargo run -- run --dry-run               # print docker commands without executing them
cargo run -- run -c config/cameras.yaml  # real run
cargo test                               # unit tests
```

Use `list` to find the `vendor_id`, `product_id` and `serial` values for your config.

## Logging

`run` writes a plain-text log (no colors, appended across runs) and also prints it to the terminal. Default file: `/tmp/camhub-supervisor.log` (the system temp dir).

```bash
tail -f /tmp/camhub-supervisor.log                          # follow it
cargo run -- run --log-file ~/camhub.log                    # custom path (parent dirs are created)
CAMHUB_LOG_FILE=/var/log/camhub.log cargo run -- run        # same, via environment
cargo run -- run --log-level debug                          # also log docker's own output
RUST_LOG=camhub_supervisor=trace cargo run -- run           # RUST_LOG overrides --log-level
```

Each line is `<UTC timestamp> <LEVEL> <module>: <message>`. At `info` you get plug/unplug events, matched rules, the docker commands run and errors; docker's output is kept at `debug`, and shown as `WARN` when a command fails.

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
      devices: ["{devnode}"]    # host[:container] device paths
      ports: ["{port}:8080"]    # host:container[/udp]
      privileged: true
      command: []               # optional, overrides the image's command
      env:
        CAMERA_SERIAL: "{serial}"

  - name: webcam
    match: { connection_type: v4l2 }
    compose:                    # action 2: docker compose
      file: ../docker/webcam_docker/docker-compose.yml   # relative to this config file
      env:
        CAMERA_DEVICE: "{devnode}"
        STREAM_PORT: "{port}"
```

Rules are checked in order and the first match wins, so put specific rules before wildcard ones.

### Placeholders

These can be used in `devices`, `ports`, `command` and `env` values:

| Placeholder    | Value                                              |
| -------------- | -------------------------------------------------- |
| `{devnode}`    | Device node, e.g. `/dev/video0` or `/dev/bus/usb/003/010` |
| `{vendor_id}`  | USB vendor ID                                      |
| `{product_id}` | USB product ID                                     |
| `{serial}`     | Serial number, empty if the device has none        |
| `{name}`       | The rule name                                      |
| `{port}`       | A free host TCP port for this camera, starting at 8080 (released on unplug) |

For `compose` rules, `env` is set as environment variables on the `docker compose` process, so reference them in the compose file as `${CAMERA_DEVICE}`.

## Layout

| File             | Role                                               |
| ---------------- | -------------------------------------------------- |
| `src/main.rs`    | CLI (`run`, `list`) and wiring                     |
| `src/config.rs`  | YAML model, matching rules, tests                  |
| `src/device.rs`  | udev device to `DeviceInfo`                        |
| `src/monitor.rs` | initial scan and the udev event loop               |
| `src/logging.rs` | log file and terminal setup                        |
| `src/docker.rs`  | Docker Engine API calls (bollard) for `docker:` rules |
| `src/runner.rs`  | starts and stops containers, tracks what is running |

## Known limitations

- Linux only, since it relies on udev.
- `compose:` rules still shell out to `docker compose`, because Compose is not part of the Docker Engine API.
- One container per physical USB device, even if it exposes several video nodes; `{devnode}` is the first node seen.
- After SIGKILL or a crash, containers keep running until the supervisor is started again (or you remove them yourself). Don't run two supervisors at once: the second one removes the first one's containers.

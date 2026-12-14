<h1 align="center">
  <img src="docs/logo.svg" alt="camhub-supervisor" width="360">
</h1>

<p align="center"><em>Plug in a camera, get a container.</em></p>

camhub-supervisor is a small Rust daemon for Linux. It starts a Docker container when you plug in a camera and removes it when you unplug it. A YAML file says which container each camera gets, and a web dashboard shows what is running.

**Contents:** [Quick start](#quick-start) · [How it works](#how-it-works) · [Configuration](#configuration) · [Dashboard](#dashboard) · [Running in Docker](#running-in-docker) · [Running with Cargo](#running-with-cargo) · [Logs](#logs) · [Troubleshooting](#troubleshooting) · [Development](#development)

## Quick start

You need a Linux machine with Docker and the `docker compose` plugin. From the repository root:

```bash
# 1. See which cameras are detected
docker compose -f docker/supervisor/docker-compose.yml run --rm supervisor list

# 2. Start the supervisor and the dashboard
docker compose -f docker/supervisor/docker-compose.yml up -d
```

Then open <http://localhost:7878>.

The provided [config/cameras.yaml](config/cameras.yaml) has two rules: one for the Intel RealSense D415, and one that starts a video stream for any other webcam. Plug in a webcam, and it appears in the dashboard with its container; click **Show video** to watch it.

To stop everything, including the camera containers:

```bash
docker compose -f docker/supervisor/docker-compose.yml stop
```

To choose your own containers, see [Configuration](#configuration). If you prefer to run it without putting the supervisor in Docker, see [Running with Cargo](#running-with-cargo).

## How it works

1. The supervisor watches udev for USB and video (V4L2) devices. Cameras already connected at startup are picked up too.
2. Each camera is compared with the rules in the config. The first rule that matches wins.
3. On plug-in, the rule's container is started: through the Docker Engine API for `docker:` rules (pulling the image if missing), or with `docker compose up -d` for `compose:` rules.
4. On unplug, the container is force-removed, or `docker compose down` is run.

Containers only live as long as both the camera and the supervisor do:

| What happens | Result |
| --- | --- |
| A camera is unplugged | Its container is stopped and removed |
| The supervisor gets Ctrl-C, `kill` (SIGTERM) or its terminal closes (SIGHUP) | Everything it started is stopped and removed |
| The supervisor crashes or gets `kill -9` | Containers keep running; the next `run` removes them (skip this with `--keep-leftovers`) |

Each container or compose project is named `camhub-<rule name>-<serial or short hash>`, so several identical cameras get separate containers. Leftovers are found through the `camhub.managed` container label and the `camhub-` project name prefix.

## Configuration

Edit [config/cameras.yaml](config/cameras.yaml), then restart the supervisor. Each entry in `cameras` has:

- a `name`;
- a `match` block, saying which camera it applies to;
- exactly one action: `docker` (run an image) or `compose` (run a compose file).

Use the [`list` command](#commands) to find the `vendor_id`, `product_id` and `serial` of your cameras.

```yaml
cameras:
  - name: realsense_d415
    match:
      connection_type: usb      # usb | v4l2 (optional)
      vendor_id: "8086"         # hex, case-insensitive, "*" = any (default)
      product_id: "0ad3"
      serial: "1234"            # optional
    docker:                     # action 1: docker run
      image: ghcr.io/thomasduvinage/camhub-realsense-d415:0.1.0
      devices: ["{devnode}"]    # host[:container] device paths
      ports: ["{port}:8080"]    # host:container[/udp]
      privileged: true
      gpus: all                 # optional, like `docker run --gpus`: all, a number or "device=0,1"
      command: []               # optional, overrides the image's command
      network_mode: bridge      # optional, like `docker run --network`; "host" excludes `ports`
      ipc: private              # optional, like `docker run --ipc`
      volumes: []               # optional, like `docker run -v`: host:container[:ro]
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

**Rule order matters:** the first match wins, so put specific rules before wildcard ones.

### Placeholders

These can be used in `devices`, `ports`, `volumes`, `command` and `env` values:

| Placeholder    | Value                                              |
| -------------- | -------------------------------------------------- |
| `{devnode}`    | Device node, e.g. `/dev/video0` or `/dev/bus/usb/003/010` |
| `{vendor_id}`  | USB vendor ID                                      |
| `{product_id}` | USB product ID                                     |
| `{serial}`     | Serial number, empty if the device has none        |
| `{name}`       | The rule name                                      |
| `{port}`       | A free host TCP port for this camera, starting at 8080 (released on unplug) |

For `compose` rules, `env` is set as environment variables on the `docker compose` process, so reference them in the compose file as `${CAMERA_DEVICE}`.

### GPU access

`gpus` needs the NVIDIA Container Toolkit on the host; `privileged` alone does not give a container the driver libraries. `compose:` rules ask for a GPU in their compose file instead (`deploy.resources.reservations.devices`).

### ROS 2

DDS discovery needs `network_mode: host`, and Fast DDS also needs `ipc: host` to use shared memory between containers and the host (see the `realsense_d415` rule). Pick the DDS with `RMW_IMPLEMENTATION` (the image must contain it) and use the same `ROS_DOMAIN_ID` as your other nodes.

### Identical cameras

Vendor and product IDs are the same for two cameras of one model. Every matching camera still gets its own container and `{port}`, but to give each one its own rule, add one of these to `match`. Put these rules before wildcard ones.

| Field       | Identifies                      | Use when                                                        |
| ----------- | ------------------------------- | --------------------------------------------------------------- |
| `serial`    | the camera itself               | `list` shows a serial that differs between your cameras         |
| `usb_port`  | the USB socket it is plugged in | no usable serial; keep each camera in its socket                |
| `udev_name` | whatever your udev rule decides | you want custom logic, or a stable `/dev` name for other tools  |

#### By USB port (no system setup)

Run [`list`](#commands) and copy `usb_port`:

```yaml
cameras:
  - name: cam_left
    match: { connection_type: v4l2, vendor_id: "046d", product_id: "08e5", usb_port: "pci-0000:00:14.0-usb-0:1.4" }
    compose: { file: ../docker/webcam_docker/docker-compose.yml, env: { CAMERA_DEVICE: "{devnode}", STREAM_PORT: "{port}" } }
  - name: cam_right
    match: { connection_type: v4l2, vendor_id: "046d", product_id: "08e5", usb_port: "pci-0000:00:14.0-usb-0:1.5" }
    compose: { file: ../docker/webcam_docker/docker-compose.yml, env: { CAMERA_DEVICE: "{devnode}", STREAM_PORT: "{port}" } }
```

The value changes if you move the camera, add a hub in between or use another computer.

#### By custom udev rule

A udev rule can name a camera by any property. The supervisor reads the `CAMHUB_NAME` property the rule sets.

1. Find the properties of each camera:

   ```bash
   udevadm info -q property -n /dev/video0 | grep -E '^ID_(VENDOR_ID|MODEL_ID|SERIAL_SHORT|PATH|V4L_CAPABILITIES)='
   ```

2. Create `/etc/udev/rules.d/99-camhub-cameras.rules` (needs root). One rule per camera, each on a single line. The file number must be above 60, so that the `ID_*` properties already exist.

   ```udev
   # Matched by socket. Here ID_PATH is the video node's, so it ends with the interface (":1.0").
   SUBSYSTEM=="video4linux", ENV{ID_V4L_CAPABILITIES}==":capture:", ENV{ID_VENDOR_ID}=="046d", ENV{ID_MODEL_ID}=="08e5", ENV{ID_PATH}=="pci-0000:00:14.0-usb-0:1.4:1.0", ENV{CAMHUB_NAME}="cam_left", SYMLINK+="cam_left"

   # Matched by serial number (follows the camera to any socket).
   SUBSYSTEM=="video4linux", ENV{ID_V4L_CAPABILITIES}==":capture:", ENV{ID_SERIAL_SHORT}=="007523022046", ENV{CAMHUB_NAME}="cam_right", SYMLINK+="cam_right"
   ```

   `==` tests a value, `=` and `+=` set one. A camera with several capture nodes matches the rule once per node; add `ENV{ID_PATH}` to pick one.

3. Reload and apply, then check:

   ```bash
   sudo udevadm control --reload-rules
   sudo udevadm trigger --subsystem-match=video4linux
   ls -l /dev/cam_left
   cargo run -- list          # shows udev_name=cam_left
   ```

4. Use the name in the config:

   ```yaml
   match: { connection_type: v4l2, udev_name: cam_left }
   ```

Restart the supervisor after changing rules or the config.

Ready-made links also exist without any rule, in `/dev/v4l/by-id/` (model and serial) and `/dev/v4l/by-path/` (socket).

## Dashboard

The dashboard is a web page on <http://localhost:7878>. It shows:

- each connected camera, the container it got, and what looks wrong;
- each container's logs, CPU (100 % is one core) and memory, plus the machine's CPU load;
- the supervisor's log;
- live video, for cameras that stream like [the webcam image](docker/webcam_docker/stream_server.py) (JPEG frames over a WebSocket on the published port);
- with an NVIDIA driver, the GPUs and each camera's GPU memory (and load, where the driver reports it). It flags a container that was given a GPU but is not using it.

It is read-only: it cannot start, stop or change anything. It has no password, so it only listens on localhost.

It [starts with Docker](#running-in-docker), or on its own next to a supervisor run with Cargo:

```bash
cargo run -p camhub-dashboard                   # http://localhost:7878
cargo run -p camhub-dashboard -- --port 9000    # another port
```

Give it the same `--config` as the supervisor (and `--log-file`, if you changed it).

**From another computer**, use an SSH tunnel: `ssh -L 7878:localhost:7878 <host>`. For video, forward the camera ports as well (one more `-L` for each).

## Running in Docker

The host only needs Docker (no Rust or `libudev-dev`). Camera containers are started on the host's daemon, next to the supervisor's, not inside it.

Run these from the repository root. Each one starts with `docker compose -f docker/supervisor/docker-compose.yml`:

| End of the command | What it does |
| --- | --- |
| `up -d` | Pull (or build) and start the supervisor and dashboard |
| `up -d --build` | Build from source and start |
| `up -d supervisor` | Start without the dashboard |
| `logs -f` | Follow the logs |
| `restart` | Apply config changes |
| `stop` | Stop both, and the camera containers |
| `run --rm supervisor list` | List connected cameras |

It starts again after a reboot (`restart: unless-stopped`).

**Another dashboard port:** put `DASHBOARD_PORT=9000` before the command.

**GPU figures in the dashboard:** add the [GPU file](docker/supervisor/docker-compose.gpu.yml):

```bash
docker compose -f docker/supervisor/docker-compose.yml -f docker/supervisor/docker-compose.gpu.yml up -d
```

### Good to know

- Access to the Docker socket amounts to root on the host.
- Don't run it together with a supervisor started by `cargo run`.
- Relative bind mounts (`./data:/data`) in a camera's compose file don't work: the path is resolved inside the supervisor container but looked up on the host. Use absolute host paths or named volumes.
- Don't give the supervisor a compose project name starting with `camhub-`, or it removes itself as a leftover at startup.

<details>
<summary>What the compose file sets up for the supervisor, and why</summary>

| Setting                         | Needed for                                                  |
| ------------------------------- | ----------------------------------------------------------- |
| `network_mode: host`            | receiving udev events; finding free host ports for `{port}` |
| `/run/udev` (read-only)         | device properties such as serial and capture capability     |
| `/var/run/docker.sock`          | starting and stopping containers                            |
| `config/`, `docker/` (read-only) | the config and the compose files it refers to              |
| `stop_grace_period: 60s`        | time to remove the camera containers on stop                |

It needs neither `privileged` nor `/dev`: the supervisor passes device paths to Docker but never opens a camera.

</details>

### Images

[CI](.github/workflows/ci.yml) publishes `camhub-supervisor` and `camhub-webcam-stream` to `ghcr.io/thomasduvinage/` (amd64 and arm64): `latest` from the default branch, `X.Y.Z` from `vX.Y.Z` tags. The RealSense image is released from [camhub-realsense-d415](https://github.com/ThomasDuvinage/camhub-realsense-d415).

A missing image is pulled when its camera is plugged in; `compose:` rules build it if the pull fails.

## Running with Cargo

Requirements:

- Linux with udev and `libudev-dev` (`pkg-config --modversion libudev` should work)
- Rust (edition 2024, a recent stable toolchain)
- Docker (the daemon socket, or `DOCKER_HOST`), plus the `docker compose` plugin if you use compose rules

### Commands

```bash
cargo run -- list                        # show connected cameras and their IDs
cargo run -- run --dry-run               # print docker commands without executing them
cargo run -- run -c config/cameras.yaml  # real run
```

With Docker only, `list` is `docker compose -f docker/supervisor/docker-compose.yml run --rm supervisor list`.

## Logs

`run` prints its log to the terminal and appends it, as plain text, to `/tmp/camhub-supervisor.log` (the system temp dir). In Docker, use `logs -f` (see [Running in Docker](#running-in-docker)).

```bash
tail -f /tmp/camhub-supervisor.log                          # follow it
cargo run -- run --log-file ~/camhub.log                    # custom path (parent dirs are created)
CAMHUB_LOG_FILE=/var/log/camhub.log cargo run -- run        # same, via environment
cargo run -- run --log-level debug                          # more detail
RUST_LOG=camhub_supervisor=trace cargo run -- run           # RUST_LOG overrides --log-level
```

Each line is `<UTC timestamp> <LEVEL> <module>: <message>`. At `info` you get plug/unplug events, matched rules, the docker commands run and errors; docker's output is logged as it arrives, so an image build shows its progress, and a silent command is reported as still running every 15 s.

## Troubleshooting

**`nvidia-smi` in a container says `Failed to initialize NVML: Unknown Error`**

Look for `no-cgroups = true` in `/etc/nvidia-container-runtime/config.toml`. With it, only privileged containers can open the GPU: set `privileged: true`, or set `no-cgroups = false` on the host (not for rootless Docker).

**GPU figures don't appear in the dashboard**

Check that you added the [GPU file](#running-in-docker). If you did, see `no-cgroups` above; the dashboard then needs `privileged: true`.

**ROS 2: Fast DDS on the host lists the topics but receives nothing**

Containers run as root, so its shared memory is probably not accessible to your user. Use Cyclone DDS, or a UDP-only Fast DDS profile.

**A newer image is not picked up**

Images already present are not updated: run `docker pull`.

**An image cannot be pulled**

No registry credentials are passed for `docker:` rules, so their images must be public.

## Development

```bash
cargo test --workspace    # unit tests
```

### Dev container

[.devcontainer/](.devcontainer/devcontainer.json) has the Rust toolchain, `libudev-dev` and the Docker CLI, so the `cargo` commands in this README work without installing anything else on the host. VS Code is not needed. From the repository root:

```bash
devpod up . --ide none                                                  # build and start, without opening an editor
docker exec -it -u vscode -w "$PWD" "$(docker ps -qf volume="$PWD")" bash   # shell inside it
```

`ssh <workspace name>.devpod` works too, but fails at setup if DevPod's `GPG_AGENT_FORWARDING` option is on and forwarding doesn't work on your machine; VS Code connects through the same entry. To fix it, run `devpod context set-options -o GPG_AGENT_FORWARDING=false`, then `devpod up` again to rewrite the entry. VS Code users can use "Reopen in Container" instead.

It uses the host's network, udev database and Docker daemon, so a real `run` in it starts real containers on the host. The repository is mounted at the same path as on the host, and builds go to `/home/vscode/target`.

### Layout

| Path | Role |
| --- | --- |
| `src/main.rs` | CLI (`run`, `list`) and wiring |
| `src/lib.rs` | the modules below, as a library the dashboard uses |
| `src/config.rs` | YAML model, matching rules, tests |
| `src/device.rs` | udev device to `DeviceInfo` |
| `src/monitor.rs` | initial scan and the udev event loop |
| `src/runner.rs` | starts and stops containers, tracks what is running |
| `src/docker/` | Docker Engine API calls (bollard) |
| `src/naming.rs` | container and compose project names |
| `src/logging.rs` | log file and terminal setup |
| `dashboard/` | the `camhub-dashboard` program (`web/` holds its HTML, CSS and JavaScript) |
| `config/` | camera rules |
| `docker/supervisor/` | image and compose files to run the supervisor in a container |
| `docker/webcam_docker/` | webcam streaming image |
| `.devcontainer/` | development environment |

## Known limitations

- Linux only, since it relies on udev.
- `compose:` rules still shell out to `docker compose`, because Compose is not part of the Docker Engine API.
- One container per physical USB device, even if it exposes several video nodes; `{devnode}` is the first node seen.
- After SIGKILL or a crash, containers keep running until the supervisor is started again (or you remove them yourself). Don't run two supervisors at once: the second one removes the first one's containers.

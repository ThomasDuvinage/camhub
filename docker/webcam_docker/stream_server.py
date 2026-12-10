"""
CamHub WebSocket frame streaming server.

Captures frames via a GStreamer pipeline (default: v4l2src ! decodebin !
videoconvert, terminated by an appsink named "sink") in a background thread
and broadcasts them as JPEG bytes to all connected WebSocket clients.

Environment variables:
  CAMERA_DEVICE    Path to the V4L2 device                     (default: /dev/video0)
  STREAM_PORT      TCP port to listen on                       (default: 8080)
  OPEN_TIMEOUT_S   Seconds to retry opening the pipeline before aborting (default: 30)
  CAMERA_PIPELINE  GStreamer pipeline description overriding the default capture
                    chain. Must contain an appsink named "sink" outputting
                    video/x-raw,format=BGR. "{device}" is substituted with
                    CAMERA_DEVICE. Use this to swap in hardware decoders,
                    libcamerasrc, or analytics elements (e.g. DeepStream's
                    nvinfer/nvdsosd) without rebuilding the image.
"""

import asyncio
import os
import sys
import threading
import time

import cv2
import gi
import numpy as np
import websockets.exceptions
import websockets.server

gi.require_version("Gst", "1.0")
from gi.repository import Gst  # noqa: E402

Gst.init(None)

DEVICE          = os.getenv("CAMERA_DEVICE",   "/dev/video0")
PORT            = int(os.getenv("STREAM_PORT",      "8080"))
FPS             = 30
JPEG_QUALITY    = 80
OPEN_TIMEOUT    = int(os.getenv("OPEN_TIMEOUT_S",   "30"))

DEFAULT_PIPELINE = (
    "v4l2src device={device} ! decodebin ! videoconvert ! "
    "video/x-raw,format=BGR ! "
    "appsink name=sink max-buffers=1 drop=true sync=false"
)
PIPELINE_TEMPLATE = os.getenv("CAMERA_PIPELINE", DEFAULT_PIPELINE)

# Shared latest JPEG frame, written by the capture thread, read by handlers.
_latest_frame: bytes | None = None
_frame_lock = threading.Lock()


def _build_pipeline(device: str) -> tuple[Gst.Pipeline, Gst.Element]:
    pipeline = Gst.parse_launch(PIPELINE_TEMPLATE.format(device=device))
    sink = pipeline.get_by_name("sink")
    if sink is None:
        raise RuntimeError('CAMERA_PIPELINE must contain an appsink named "sink"')
    return pipeline, sink


def _has_bus_error(pipeline: Gst.Pipeline) -> bool:
    msg = pipeline.get_bus().timed_pop_filtered(0, Gst.MessageType.ERROR)
    if msg is None:
        return False
    err, debug = msg.parse_error()
    print(f"[camera] pipeline error: {err} ({debug})", flush=True)
    return True


def _open_capture(device: str, timeout_s: int) -> tuple[Gst.Pipeline, Gst.Element]:
    """Open the capture pipeline, retrying once per second until timeout."""
    for attempt in range(timeout_s):
        pipeline, sink = _build_pipeline(device)
        pipeline.set_state(Gst.State.PLAYING)
        ret, state, _ = pipeline.get_state(5 * Gst.SECOND)

        if ret == Gst.StateChangeReturn.SUCCESS and state == Gst.State.PLAYING:
            print(f"[camera] opened {device}", flush=True)
            return pipeline, sink

        _has_bus_error(pipeline)
        pipeline.set_state(Gst.State.NULL)
        print(f"[camera] waiting for {device} ({attempt + 1}/{timeout_s}) ...", flush=True)
        time.sleep(1)

    print(f"[camera] FATAL: cannot open {device} after {timeout_s} s", flush=True)
    # Exit so Docker's restart policy brings us back once the device appears.
    os._exit(1)


def _pull_frame(sink: Gst.Element) -> np.ndarray | None:
    """Blocks until the next sample is available; returns a BGR ndarray or None."""
    sample = sink.emit("pull-sample")
    if sample is None:
        return None

    buf = sample.get_buffer()
    caps = sample.get_caps().get_structure(0)
    width, height = caps.get_value("width"), caps.get_value("height")

    ok, mapinfo = buf.map(Gst.MapFlags.READ)
    if not ok:
        return None
    try:
        return np.ndarray((height, width, 3), buffer=mapinfo.data, dtype=np.uint8).copy()
    finally:
        buf.unmap(mapinfo)


def capture_loop() -> None:
    """Background thread: continuously read frames and store the latest one."""
    global _latest_frame

    pipeline, sink = _open_capture(DEVICE, OPEN_TIMEOUT)

    while True:
        frame = _pull_frame(sink)
        if frame is None:
            print(f"[camera] read failed, reopening {DEVICE}", flush=True)
            pipeline.set_state(Gst.State.NULL)
            pipeline, sink = _open_capture(DEVICE, OPEN_TIMEOUT)
            continue

        _, buf = cv2.imencode(".jpg", frame, [cv2.IMWRITE_JPEG_QUALITY, JPEG_QUALITY])
        with _frame_lock:
            _latest_frame = buf.tobytes()


async def stream_handler(websocket: websockets.server.WebSocketServerProtocol) -> None:
    """Send the latest frame to this client at FPS rate."""
    interval = 1.0 / FPS
    try:
        while True:
            with _frame_lock:
                frame = _latest_frame
            if frame is not None:
                await websocket.send(frame)
            await asyncio.sleep(interval)
    except websockets.exceptions.ConnectionClosed:
        pass


async def main() -> None:
    t = threading.Thread(target=capture_loop, daemon=True, name="capture")
    t.start()

    print(f"[server] ws://0.0.0.0:{PORT}/stream  device={DEVICE}", flush=True)
    async with websockets.server.serve(stream_handler, "0.0.0.0", PORT):
        await asyncio.Future()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        sys.exit(0)

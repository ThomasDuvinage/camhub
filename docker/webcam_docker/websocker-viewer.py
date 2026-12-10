"""
CamHub stream viewer — connects to a running camhub/webcam-stream container
and displays the JPEG frames in an OpenCV window.

Usage:
  python3 docker/websocker-viewer.py [ws://localhost:8080/stream]

Press 'q' or ESC to quit.
"""

import asyncio
import sys

import cv2
import numpy as np
from websockets.asyncio.client import connect

URL = sys.argv[1] if len(sys.argv) > 1 else "ws://localhost:8080/stream"
# Each camera gets its own port: first camera → 8080, second → 8081, etc.
# Pass the URL explicitly to target a specific camera, e.g.:
#   python3 websocker-viewer.py ws://localhost:8081/stream
FRAME_TIMEOUT = 10   # seconds to wait for the first frame before aborting
DISPLAY = True       # set False to dump frames to disk instead of showing a window


async def view() -> None:
    print(f"Connecting to {URL} ...", flush=True)

    try:
        async with connect(URL) as ws:
            print("Connected. Waiting for first frame "
                  f"(timeout {FRAME_TIMEOUT} s) ...", flush=True)

            frame_count = 0
            while True:
                try:
                    data = await asyncio.wait_for(ws.recv(), timeout=FRAME_TIMEOUT)
                except TimeoutError:
                    print(
                        f"\nERROR: no frame received after {FRAME_TIMEOUT} s.\n"
                        "  • Is the container running?  docker ps\n"
                        "  • Did the camera device get passed through?\n"
                        "    Check 'docker inspect <id>' for Devices.\n"
                        "  • Is stream_server.py still opening the camera?\n"
                        "    docker logs <container_id>",
                        flush=True,
                    )
                    return

                if not isinstance(data, bytes):
                    continue

                arr = np.frombuffer(data, np.uint8)
                frame = cv2.imdecode(arr, cv2.IMREAD_COLOR)
                if frame is None:
                    print("WARN: could not decode frame — not JPEG?", flush=True)
                    continue

                frame_count += 1
                if frame_count == 1:
                    print(f"First frame: {frame.shape[1]}x{frame.shape[0]}", flush=True)

                if DISPLAY:
                    cv2.imshow("CamHub Stream", frame)
                    key = cv2.waitKey(1) & 0xFF
                    if key in (ord("q"), 27):
                        break
                else:
                    fname = f"frame_{frame_count:06d}.jpg"
                    cv2.imwrite(fname, frame)
                    print(f"Saved {fname}", flush=True)
                    if frame_count >= 5:
                        print("Saved 5 frames — done.", flush=True)
                        break

    except OSError as e:
        print(f"\nERROR: cannot connect to {URL}\n  {e}", flush=True)
        print("  Make sure the container is running: docker ps", flush=True)
        sys.exit(1)

    cv2.destroyAllWindows()


if __name__ == "__main__":
    try:
        asyncio.run(view())
    except KeyboardInterrupt:
        cv2.destroyAllWindows()

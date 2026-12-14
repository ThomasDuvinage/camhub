# Debian's base (not python:3.11-slim): that image ships its own /usr/local
# Python build, isolated from the system Python that apt's python3-gi/
# python3-opencv target — importing "gi" fails across that split. Installing
# everything through apt keeps it on one interpreter/ABI.
FROM debian:trixie-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
        python3-gi \
        gir1.2-gstreamer-1.0 \
        python3-opencv \
        python3-numpy \
        python3-websockets \
        gstreamer1.0-tools \
        gstreamer1.0-plugins-base \
        gstreamer1.0-plugins-good \
        gstreamer1.0-plugins-bad \
        libgstreamer1.0-0 \
        libgstreamer-plugins-base1.0-0 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY stream_server.py .

ENV CAMERA_DEVICE=/dev/video0
ENV STREAM_PORT=8080

EXPOSE 8080

CMD ["python3", "stream_server.py"]

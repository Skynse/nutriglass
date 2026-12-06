// OV3660 camera on the Freenove ESP32-S3-CAM board.
//
// The camera is never initialised on the boot path: a background probe tries
// once shortly after boot, and /capture retries lazily (with backoff and a
// bounded number of attempts) if that probe failed. A missing/broken camera
// therefore only disables /capture, never WiFi, HTTP or the sensor.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_camera.h"
#include "esp_err.h"

// Creates the camera mutex. Call before any other camera function.
void ng_camera_init(void);

// Starts the low-priority background probe (core 0). Returns immediately.
void ng_camera_start_probe(void);

// Ensures the camera is initialised, applying the retry/backoff policy.
esp_err_t ng_camera_ensure(void);

// Acquires one JPEG frame. On success the camera mutex is held until
// ng_camera_release() is called with the returned frame buffer.
camera_fb_t *ng_camera_acquire(void);

// Returns the frame buffer and releases the camera mutex.
void ng_camera_release(camera_fb_t *fb);

// Copies the detected sensor name ("OV3660", "none", ...) into buf.
void ng_camera_name(char *buf, size_t len);

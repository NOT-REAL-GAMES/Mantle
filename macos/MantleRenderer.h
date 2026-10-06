#ifndef MANTLE_RENDERER_H
#define MANTLE_RENDERER_H
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Trusted embedding ABI. Calls for a handle must be serialized on its owning
 * thread; there are no callbacks or reentrancy. CAMetalLayer outlives the handle.
 * All input buffers are copied before returning. No guest receives these APIs.
 * CSS coordinates are top-left document coordinates; clip is always required.
 * color/border_color are straight-alpha sRGB floats in [0,1]. */
typedef struct { float x, y, width, height; } MantleGpuRect;
typedef struct { float r, g, b, a; } MantleGpuColor;
typedef struct {
    MantleGpuRect rect, clip;
    MantleGpuColor color, border_color;
    float border_width, radius;
    uint64_t texture;
    float u0, v0, u1, v1;
    uint32_t kind;
} MantleGpuCommand;
/* A null layer creates a headless Metal renderer. Null return means failure;
 * mantle_renderer_error(NULL) retrieves the calling thread's creation error. */
void *mantle_renderer_create(void *layer);
void mantle_renderer_destroy(void *handle);
/* id must be nonzero; kind 1 = tightly packed R8 coverage, 2 = tightly packed
 * straight-alpha RGBA8 sRGB. Upload replaces an id atomically. 0 = success. */
int32_t mantle_renderer_upload(void *handle, uint64_t id, uint32_t width, uint32_t height,
                              uint32_t kind, const uint8_t *data, size_t length);
void mantle_renderer_remove(void *handle, uint64_t id);
/* kind 0 = rounded solid/border, 1 = tinted coverage, 2 = RGBA image.
 * Kind 2 multiplies texture alpha by color.a; color RGB is ignored.
 * Commands remain in order, including adjacent texture batches.
 * Width/height are viewport CSS units, scale is backing scale, scroll is CSS.
 * Zero dimensions suspend drawing. 0 = success, 1 = temporarily skipped
 * (occlusion/timeout/zero size), -1 = error. Caller retries on next invalidation. */
int32_t mantle_renderer_render(void *handle, const MantleGpuCommand *commands, size_t count,
                              float width, float height, float scale, float scroll_x, float scroll_y);
/* Rerenders the last submitted commands through the same GPU pipeline to an
 * RGBA8 sRGB target and copies pixels to owned memory. Pixels are top-left,
 * premultiplied in linear light then sRGB encoded. Returns byte length, or 0.
 * Caller frees only the returned buffer with the exact returned length. */
size_t mantle_renderer_capture(void *handle, uint8_t **data, uint32_t *width, uint32_t *height);
void mantle_renderer_bytes_free(uint8_t *data, size_t length);
/* Returned UTF-8 strings must be freed with mantle_renderer_string_free.
 * Stats account owned logical allocations, excluding driver/swapchain memory. */
char *mantle_renderer_stats(void *handle);
char *mantle_renderer_error(void *handle);
void mantle_renderer_string_free(char *text);
#ifdef __cplusplus
}
#endif
#endif

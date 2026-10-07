#ifndef MANTLE_BRIDGE_H
#define MANTLE_BRIDGE_H
#include <stdint.h>
#include "MantleRenderer.h"
/* Trusted native embedding only: serialize all calls for one handle on its
 * creating thread. Inputs are NUL-terminated UTF-8, valid for the call.
 * Measurement callbacks must not reenter or destroy the handle.
 * Cancel on navigation start; destroy exactly once when the owner closes. */
typedef void (*MantleMeasure)(const char *text, float font_size, int32_t bold, float max_width, float *width, float *height);
typedef struct { uint32_t tag; float value; } MantleFontVariation;
/* Computed styles shared with paint. All pointers expire on callback return.
 * line_height -1 = normal; >=0 = used CSS pixels. Alignment: 0=start, 1=end,
 * 2=left, 3=right, 4=center, 5=justify. Direction: 0=ltr, 1=rtl. */
typedef struct {
    float font_size;
    int32_t bold;
    const char *const *font_families;
    size_t font_family_count;
    float line_height;
    int32_t text_align, direction;
    float font_weight;
    const MantleFontVariation *font_variations;
    size_t font_variation_count;
} MantleTextStyle;
typedef void (*MantleMeasureStyled)(const char *text, const MantleTextStyle *style, float max_width, float *width, float *height);
void *mantle_create(void);
void mantle_destroy(void *handle);
void mantle_cancel(void *handle);
/* Returned strings are UTF-8 JSON and must be freed with mantle_string_free. */
/* Bounded document decoding. Input bytes are borrowed only for this call.
 * BOM, HTTP charset, early HTML meta, then the supplied fallback determine encoding. */
char *mantle_decode_html(const uint8_t *bytes, size_t length, const char *transport_label, const char *default_label);
char *mantle_open(void *handle, const char *url, const char *html);
int32_t mantle_add_style(void *handle, const char *css);
int32_t mantle_add_style_for(void *handle, const char *url, const char *css);
int32_t mantle_set_script(void *handle, const char *source);
/* A static classic-script response belongs to the current document generation.
 * source is copied; error is NULL on success. Stale/duplicate responses fail. */
int32_t mantle_script_response(void *handle, uint64_t generation, uint64_t node, const char *source, const char *error);
/* Image response is revision-scoped; pixels have already passed PNG admission.
 * Zero request denotes a static document image; dynamic requests carry revisions. */
int32_t mantle_image_response(void *handle, uint64_t generation, uint64_t node, uint64_t request, uint32_t width, uint32_t height, const char *error);
/* Screen dimensions in CSS pixels and the backing scale, from the native window. */
int32_t mantle_environment(void *handle, double screen_width, double screen_height, double scale);
int32_t mantle_event(void *handle, uint64_t node, const char *kind, const char *value, const char *key);
char *mantle_frame(void *handle, float width, float height, MantleMeasure measure);
char *mantle_frame_styled(void *handle, float width, float height, MantleMeasureStyled measure);
typedef struct { float x, y; } MantlePoint;
/* Read-only snapshot queries and pure effects. Returned JSON is freed with
 * mantle_string_free. Begin once per GPU frame; no document VM/layout advances.
 * Coordinates are CSS pixels in document space; seconds is document elapsed
 * active animation time. All pointers are copied/read within each call. */
char *mantle_spatial_begin(void *handle, MantleGpuRect viewport, double seconds);
char *mantle_spatial_weights(void *handle, uint64_t node, const MantlePoint *points, size_t count);
char *mantle_relative_query(void *handle, const char *space, const char *target, uint64_t node, MantlePoint point);
char *mantle_relative_viewport(void *handle, const char *name, MantleGpuRect bounds);
char *mantle_spatial_statistics(void *handle);
/* Bundled Test262 diagnostic fixture only. The worker owns isolated VM realms
 * and never accesses the document. Polling/DOM updates stay on the owner thread.
 * Navigation and destruction cancel work cooperatively between bounded steps. */
/* Generic native roots: call before the first document; strings are copied.
 * The core selects known bundled assets. Pages cannot choose filesystem paths. */
char *mantle_native_resources(void *handle, const char *bundle_root, const char *diagnostics_root, const char *environment_json);
void mantle_native_active(void *handle, int32_t active);
char *mantle_test262_snapshot(void *handle);
void mantle_error(void *handle, const char *message);
void mantle_string_free(char *value);
#endif

#ifndef MANTLE_BRIDGE_H
#define MANTLE_BRIDGE_H
#include <stdint.h>
#include "MantleRenderer.h"
/* Trusted native embedding only: serialize all calls for one handle on its
 * creating thread. Inputs are NUL-terminated UTF-8, valid for the call.
 * Measurement callbacks must not reenter or destroy the handle.
 * Cancel on navigation start; destroy exactly once when the owner closes. */
typedef void (*MantleMeasure)(const char *text, float font_size, int32_t bold, float max_width, float *width, float *height);
void *mantle_create(void);
void mantle_destroy(void *handle);
void mantle_cancel(void *handle);
/* Returned strings are UTF-8 JSON and must be freed with mantle_string_free. */
char *mantle_open(void *handle, const char *url, const char *html);
int32_t mantle_add_style(void *handle, const char *css);
int32_t mantle_add_style_for(void *handle, const char *url, const char *css);
int32_t mantle_set_script(void *handle, const char *source);
int32_t mantle_event(void *handle, uint64_t node, const char *kind, const char *value, const char *key);
char *mantle_frame(void *handle, float width, float height, MantleMeasure measure);
void mantle_error(void *handle, const char *message);
void mantle_string_free(char *value);
#endif

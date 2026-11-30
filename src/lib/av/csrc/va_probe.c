/* Built only to see whether libva's headers are there (build.rs). */
#include <va/va.h>
#include <va/va_drmcommon.h>

int tav_va_probe(void) {
    return VA_EXPORT_SURFACE_COMPOSED_LAYERS;
}

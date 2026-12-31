#ifndef VISE_COMPAT_VICEHOOK_V015_H
#define VISE_COMPAT_VICEHOOK_V015_H

/*
 * VISE clean-room MIT compatibility header: ViceHook 0.15.0 C ABI additions.
 * Not included from vicehook_v010.h. VH_BLOCK_MOUSE_POINTER is not part of the
 * 0.14.2 surface (compat/tests/vicehook_0142_parity_tests.cpp locks that).
 */

#include "vicehook_v010.h"

/* Bit 8. Without a layer that clips the cursor this is VH_BLOCK_MOUSE, and the
   stored block flags keep the 0.14 bits only. */
#ifndef VH_BLOCK_MOUSE_POINTER
#  define VH_BLOCK_MOUSE_POINTER 8u
#endif

/* A .ttf/.otf/.ttc path (relative to ViceHook's folder unless absolute) or an
   installed family. weight is 1..999, or 0 for the file's own weight (a family
   treats 0 as 400). The same file or family + weight + italic returns the same
   id. Ids start at 64. -1 when the file or family is unusable, the weight is
   out of range, or 64 custom fonts are already registered. Nothing is installed. */
VH_API int createFont(const char* utf8PathOrFamily, int weight, BOOL italic);

/* Width of utf8 in a built-in font (0..5) or a custom id, as a fraction of the
   window width. Same units as getTextWidth, trailing spaces included. Any other
   id measures as font 0. */
VH_API float getTextWidthFont(const char* utf8, float size, int font);

/* Width, height, frame count, and total duration in milliseconds. Any pointer
   may be NULL. Still pictures report one frame and 0 duration. GIF frame delays
   under 20 ms count as 100 ms. FALSE for a bad id or a file that cannot be read. */
VH_API BOOL getImageInfo(int texture, int* width, int* height, int* frames, int* durationMs);

/* One frame of an animated GIF. An index past the last frame wraps. A negative
   frame draws nothing. Any other picture draws like drawImage. */
VH_API void drawImageFrame(int texture, int frame, float x, float y, float w, float h, float opacity);

#endif /* VISE_COMPAT_VICEHOOK_V015_H */

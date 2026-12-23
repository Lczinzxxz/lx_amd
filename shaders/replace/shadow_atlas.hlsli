#ifndef CLANCY_SHADOW_ATLAS_INCLUDED
#define CLANCY_SHADOW_ATLAS_INCLUDED

// The byte of the ray-traced local shadows' atlas (`rt_local_shadows` medium and above): a pixel's shadow value v
// (stored as round(63 sqrt(v))) and its class (0 to 3), in 8 x 8 tiles that the tiled lighting reads as a plain
// visibility, byte / 255.
//
// The console's passes store min(class, 3) << 6 | round(63 sqrt(v)): read as a visibility, a pixel in full shadow
// of class 3 (0xC0) is lit at 192/255, and the tiles with an atlas block lose their shadow (squares of light
// around local lights). The host's layout puts the value above the class, round(63 sqrt(v)) << 2 | min(class, 3),
// which the lighting reads within 3/255 of sqrt(v). Every pass that stores or reads the atlas takes it: the seven
// replacements that include this file and the two translated writers (`crates/clancy-shader`, by_hash/code.rs,
// `CLANCY_SHADOW_ATLAS`).
//
// Built with CLANCY_ATLAS_CONSOLE defined (the build's `atlas-console/` folder), the console's layout, which the
// layer loads with CLANCY_SHADOW_ATLAS=0, when the translated writers keep the console's code too.
#ifdef CLANCY_ATLAS_CONSOLE
#define ATLAS_VALUE(b) (63u & (b))
#define ATLAS_CLASS(b) (((b) >> 6u) & 3u)
#define ATLAS_PACK(value, cls) (((cls) << 6u) | (value))
#else
#define ATLAS_VALUE(b) ((b) >> 2u)
#define ATLAS_CLASS(b) ((b) & 3u)
#define ATLAS_PACK(value, cls) (((value) << 2u) | (cls))
#endif

#endif

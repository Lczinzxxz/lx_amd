#include <vise/compat/vicehook_v030.h>
#include <stddef.h>

_Static_assert(sizeof(VhPhoneReminder) == 16 && offsetof(VhPhoneReminder, kind) == 12, "Reminder layout");
_Static_assert(VH_SCENE_BOOL == 1 && VH_SCENE_INT == 2 && VH_SCENE_FLOAT == 3 && VH_SCENE_HASH == 4, "Scene kinds");
_Static_assert(VH_REMINDER_TEXT == 1 && VH_REMINDER_SOCIAL == 2 && VH_REMINDER_NEWS == 3, "Reminder kinds");
_Static_assert(VH_PHONE_TILE_BADGE == 1, "VH_PHONE_TILE_BADGE value");
_Static_assert(sizeof(VhPhoneThread) == 16u, "VhPhoneThread ABI layout");
_Static_assert(offsetof(VhPhoneThread, messages) == 4u, "VhPhoneThread::messages offset");
_Static_assert(offsetof(VhPhoneThread, newest) == 8u, "VhPhoneThread::newest offset");
_Static_assert(offsetof(VhPhoneThread, unread) == 12u, "VhPhoneThread::unread offset");
_Static_assert(sizeof(VhPauseRowInfo) == 20u, "VhPauseRowInfo ABI layout");
_Static_assert(offsetof(VhPauseRowInfo, inList) == 4u, "VhPauseRowInfo::inList offset");
_Static_assert(offsetof(VhPauseRowInfo, focused) == 8u, "VhPauseRowInfo::focused offset");
_Static_assert(offsetof(VhPauseRowInfo, opened) == 12u, "VhPauseRowInfo::opened offset");
_Static_assert(offsetof(VhPauseRowInfo, pageOpen) == 16u, "VhPauseRowInfo::pageOpen offset");
_Static_assert(VH_STREAM_CLIP_DICTIONARY == 67u, "VH_STREAM_CLIP_DICTIONARY ABI value");
_Static_assert(sizeof(VhAtlasPlace) == 28u, "VhAtlasPlace ABI layout");
_Static_assert(offsetof(VhAtlasPlace, originX) == 16u, "VhAtlasPlace::originX offset");
_Static_assert(offsetof(VhAtlasPlace, advance) == 24u, "VhAtlasPlace::advance offset");
_Static_assert(sizeof(VhStreamFile) == 280u, "VhStreamFile ABI layout");
_Static_assert(offsetof(VhStreamFile, hash) == 256u, "VhStreamFile::hash offset");
_Static_assert(offsetof(VhStreamFile, type) == 260u, "VhStreamFile::type offset");
_Static_assert(offsetof(VhStreamFile, key) == 264u, "VhStreamFile::key offset");
_Static_assert(offsetof(VhStreamFile, index) == 272u, "VhStreamFile::index offset");
_Static_assert(offsetof(VhStreamFile, flags) == 276u, "VhStreamFile::flags offset");

_Static_assert(VH_TEXT_ONE_LINE == 0 && VH_TEXT_WRAP == 1 && VH_TEXT_SHRINK == 2, "Text fit modes");
_Static_assert(sizeof(VhTextStyle) == 64u, "VhTextStyle ABI layout");
_Static_assert(offsetof(VhTextStyle, size) == 0u, "VhTextStyle::size offset");
_Static_assert(offsetof(VhTextStyle, font) == 4u, "VhTextStyle::font offset");
_Static_assert(offsetof(VhTextStyle, textSize) == 8u, "VhTextStyle::textSize offset");
_Static_assert(offsetof(VhTextStyle, rgba) == 12u, "VhTextStyle::rgba offset");
_Static_assert(offsetof(VhTextStyle, rgbaBottom) == 16u, "VhTextStyle::rgbaBottom offset");
_Static_assert(offsetof(VhTextStyle, outline) == 20u, "VhTextStyle::outline offset");
_Static_assert(offsetof(VhTextStyle, outlineRgba) == 24u, "VhTextStyle::outlineRgba offset");
_Static_assert(offsetof(VhTextStyle, shadowX) == 28u, "VhTextStyle::shadowX offset");
_Static_assert(offsetof(VhTextStyle, shadowY) == 32u, "VhTextStyle::shadowY offset");
_Static_assert(offsetof(VhTextStyle, shadowBlur) == 36u, "VhTextStyle::shadowBlur offset");
_Static_assert(offsetof(VhTextStyle, shadowRgba) == 40u, "VhTextStyle::shadowRgba offset");
_Static_assert(offsetof(VhTextStyle, tracking) == 44u, "VhTextStyle::tracking offset");
_Static_assert(offsetof(VhTextStyle, noKerning) == 48u, "VhTextStyle::noKerning offset");
_Static_assert(offsetof(VhTextStyle, align) == 52u, "VhTextStyle::align offset");
_Static_assert(offsetof(VhTextStyle, fit) == 56u, "VhTextStyle::fit offset");
_Static_assert(offsetof(VhTextStyle, lineSpacing) == 60u, "VhTextStyle::lineSpacing offset");

_Static_assert(sizeof(VhScriptSpawns) == 20u, "VhScriptSpawns ABI layout");
_Static_assert(offsetof(VhScriptSpawns, thread) == 0u, "VhScriptSpawns::thread offset");
_Static_assert(offsetof(VhScriptSpawns, script) == 4u, "VhScriptSpawns::script offset");
_Static_assert(offsetof(VhScriptSpawns, vehicles) == 8u, "VhScriptSpawns::vehicles offset");
_Static_assert(offsetof(VhScriptSpawns, peds) == 12u, "VhScriptSpawns::peds offset");
_Static_assert(offsetof(VhScriptSpawns, objects) == 16u, "VhScriptSpawns::objects offset");

_Static_assert(VH_HANDLING_MASS == 0x4BC594CBu && VH_HANDLING_TOP_SPEED == 0xB52D7A76u &&
               VH_HANDLING_SPEED_CAP == 0x03F0E258u && VH_HANDLING_TURN_CAP == 0xA53EB712u &&
               VH_HANDLING_UPSHIFT == 0x138D6563u && VH_HANDLING_GEAR_COUNT == 0xF74439D3u &&
               VH_HANDLING_GEAR_RATIO(2) == 0x1A356EF3u && VH_HANDLING_GRIP == 0x6FAD1258u &&
               VH_HANDLING_BRAKE_FORCE == 0x16AA4AD2u && VH_HANDLING_TRACTION_BIAS == 0x5AE5DD39u &&
               VH_HANDLING_LOW_SPEED_TRACTION_LOSS == 0x320358FFu &&
               VH_HANDLING_STEERING_LOCK == 0x4E509B0Du &&
               VH_HANDLING_HANDBRAKE_FORCE == 0x69876089u &&
               VH_HANDLING_WHEEL_MASS == 0x80EFA1C7u && VH_HANDLING_BRAKE_BIAS == 0xDE308644u,
               "VH_HANDLING_* constants");

int vise_vicehook_0200_c11_check(void)
{
    return VH_STREAM_CLIP_DICTIONARY == 67u && sizeof(VhAtlasPlace) == 28u &&
           sizeof(VhStreamFile) == 280u && sizeof(VhTextStyle) == 64u &&
           sizeof(VhScriptSpawns) == 20u;
}

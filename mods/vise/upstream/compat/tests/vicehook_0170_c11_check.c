#include <vise/compat/vicehook_v017.h>
#include <stddef.h>

_Static_assert(VH_BLOCK_KEYBOARD == 1, "VH_BLOCK_KEYBOARD ABI value");
_Static_assert(VH_BLOCK_PAD_NAV == 2, "VH_BLOCK_PAD_NAV ABI value");
_Static_assert(VH_BLOCK_MOUSE == 4, "VH_BLOCK_MOUSE ABI value");
_Static_assert(VH_BLOCK_MOUSE_POINTER == 8, "VH_BLOCK_MOUSE_POINTER ABI value");
_Static_assert(VH_PAD_XBOX == 1, "VH_PAD_XBOX ABI value");
_Static_assert(VH_PAD_PLAYSTATION == 2, "VH_PAD_PLAYSTATION ABI value");
_Static_assert(VH_PAD_OTHER == 3, "VH_PAD_OTHER ABI value");
_Static_assert(VH_MARKER_WAYPOINT == 0x85C4987Bu, "VH_MARKER_WAYPOINT ABI value");
_Static_assert(VH_MARKER_FRIENDLY == 0xFAAB68A9u, "VH_MARKER_FRIENDLY ABI value");
_Static_assert(VH_MARKER_OBJECTIVE == 0x1857A152u, "VH_MARKER_OBJECTIVE ABI value");
_Static_assert(VH_MARKER_SAFEHOUSE == 0xFA79D23Fu, "VH_MARKER_SAFEHOUSE ABI value");
_Static_assert(VH_MARKER_COLOUR_RED == 0x4A03AC42u, "VH_MARKER_COLOUR_RED ABI value");
_Static_assert(VH_MARKER_COLOUR_GREEN == 0x0493C56Cu, "VH_MARKER_COLOUR_GREEN ABI value");
_Static_assert(VH_MARKER_COLOUR_LIGHT_BLUE == 0xBAA4FFB4u, "VH_MARKER_COLOUR_LIGHT_BLUE ABI value");
_Static_assert(VH_MARKER_COLOUR_YELLOW == 0x020EAFA0u, "VH_MARKER_COLOUR_YELLOW ABI value");
_Static_assert(VH_MARKER_COLOUR_GOLD == 0x1AD05544u, "VH_MARKER_COLOUR_GOLD ABI value");
_Static_assert(VH_MARKER_COLOUR_ORANGE == 0x5496DDC0u, "VH_MARKER_COLOUR_ORANGE ABI value");
_Static_assert(VH_MARKER_COLOUR_PURPLE == 0x3B249995u, "VH_MARKER_COLOUR_PURPLE ABI value");
_Static_assert(VH_MARKER_COLOUR_PINK == 0x550E9B04u, "VH_MARKER_COLOUR_PINK ABI value");
_Static_assert(VH_MARKER_COLOUR_WHITE == 0x3E772F40u, "VH_MARKER_COLOUR_WHITE ABI value");
_Static_assert(VH_MARKER_COLOUR_GREY == 0x4BDC0561u, "VH_MARKER_COLOUR_GREY ABI value");
_Static_assert(VH_WORLD_PEDS == 0, "VH_WORLD_PEDS ABI value");
_Static_assert(VH_WORLD_VEHICLES == 1, "VH_WORLD_VEHICLES ABI value");
_Static_assert(VH_WORLD_OBJECTS == 2, "VH_WORLD_OBJECTS ABI value");
_Static_assert(VH_WORLD_PICKUPS == 3, "VH_WORLD_PICKUPS ABI value");
_Static_assert(VH_NOTICE_TIP == 4, "VH_NOTICE_TIP ABI value");
_Static_assert(VH_NOTICE_TOAST == 11, "VH_NOTICE_TOAST ABI value");
_Static_assert(VH_MONEY_WALLET == 0, "VH_MONEY_WALLET ABI value");
_Static_assert(VH_MONEY_STASH == 1, "VH_MONEY_STASH ABI value");
_Static_assert(VH_MONEY_CHECKING == 2, "VH_MONEY_CHECKING ABI value");
_Static_assert(VH_MONEY_SAVINGS == 3, "VH_MONEY_SAVINGS ABI value");
_Static_assert(VH_ITEM_ACTION == 0, "VH_ITEM_ACTION ABI value");
_Static_assert(VH_ITEM_TOGGLE == 1, "VH_ITEM_TOGGLE ABI value");
_Static_assert(VH_ITEM_CHOICE == 2, "VH_ITEM_CHOICE ABI value");
_Static_assert(VH_ITEM_SLIDER == 3, "VH_ITEM_SLIDER ABI value");
_Static_assert(VH_ITEM_LINK == 4, "VH_ITEM_LINK ABI value");
_Static_assert(VH_ITEM_INFO == 5, "VH_ITEM_INFO ABI value");
_Static_assert(VH_PLUGIN_SWITCHED_OFF == 0x20564801u, "VH_PLUGIN_SWITCHED_OFF ABI value");
_Static_assert(VH_KEY_CONSOLE == 0, "VH_KEY_CONSOLE ABI value");
_Static_assert(VH_KEY_RELOAD == 1, "VH_KEY_RELOAD ABI value");
_Static_assert(VH_KEY_COUNT == 2, "VH_KEY_COUNT ABI value");
_Static_assert(VH_RPFMOD_UNKNOWN == -2, "VH_RPFMOD_UNKNOWN ABI value");
_Static_assert(VH_RPFMOD_FAILED == -1, "VH_RPFMOD_FAILED ABI value");
_Static_assert(VH_RPFMOD_QUEUED == 0, "VH_RPFMOD_QUEUED ABI value");
_Static_assert(VH_RPFMOD_RUNNING == 1, "VH_RPFMOD_RUNNING ABI value");
_Static_assert(VH_RPFMOD_DONE == 2, "VH_RPFMOD_DONE ABI value");
_Static_assert(sizeof(VhFlow) == 16u, "VhFlow ABI layout");
_Static_assert(sizeof(VhMouse) == 24u, "VhMouse ABI layout");
_Static_assert(sizeof(VhMarkerInfo) == 16u, "VhMarkerInfo ABI layout");
_Static_assert(sizeof(VhMenuItem) == 64u, "VhMenuItem ABI layout");
_Static_assert(sizeof(VhPresent) == 72u, "VhPresent ABI layout");

int vise_vicehook_0170_c11_check(void) { return VH_WORLD_PICKUPS == 3; }

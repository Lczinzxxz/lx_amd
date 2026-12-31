#include "save_protection.hpp"
#include "trainer.hpp"
#include "menu_rows.hpp"

#include <vise_natives.hpp>
#include <vise_story.hpp>

namespace vise_menu {

bool Trainer::model_change_blocked_by_save() const {
    {
        std::lock_guard lock(state_mutex_);
        if (!save_protection_enabled_)
            return false;
    }
    return inv_.call<bool>(vise::natives::MISC::_IS_SAVE_IN_PROGRESS);
}

void Trainer::advance_save_protection(vise::NativeHandle ped, double dt_sec) {
    if (!ped.valid())
        return;
    const auto is_current = [ped](vise::NativeHandle candidate) {
        return candidate.lo == ped.lo && candidate.hi == ped.hi;
    };
    const bool temporary = std::any_of(morphed_temp_peds_.begin(), morphed_temp_peds_.end(), is_current) ||
        (pending_ped_morph_.new_ped.valid() && is_current(pending_ped_morph_.new_ped));
    std::optional<uint64_t> writes;
    // Establish the baseline as soon as the menu begins a model switch. The
    // storage callback runs on the save worker and only publishes a counter.
    if (temporary || pending_ped_morph_.phase != PedMorphPhase::Idle) {
        vise::NativeCall call{};
        if (inv_.call_raw(vise::story::save_write_count_hash, call))
            writes = call.return_u64();
    }
    save_protection_.observe(temporary, writes);
    std::lock_guard lock(state_mutex_);
    // Banner timing is presentation only. observe() above is unchanged.
    save_warning_ = save_protection_enabled_ ? save_protection_.warning() : SaveWarning::none;
    save_warning_banner_.advance(save_warning_, dt_sec);
}

void Trainer::add_save_protection_rows(MenuPage& page) {
    bool enabled = false;
    {
        std::lock_guard lock(state_mutex_);
        enabled = save_protection_enabled_;
    }
    page.rows.push_back(make_toggle(
        "Save Protection",
        "Pauses model changes during a detected story save and tracks NPC disguises. Banner timing is Settings > Save Warning. Restore before saving.",
        enabled,
        [this](bool on) {
            {
                std::lock_guard lock(state_mutex_);
                save_protection_enabled_ = on;
                if (!on)
                    save_warning_ = SaveWarning::none;
            }
            if (!save_profile())
                notify("Could not save the Save Protection preference");
        }));
    page.rows.push_back(make_action(
        "Restore Original Protagonist",
        "Return to the Jason or Lucia ped preserved by Model Changer before saving.",
        [this]() { restore_original_protagonist(); }, "RESTORE"));
    page.rows.push_back(make_action(
        "Restore Character (Failsafe)",
        "Emergency recovery if stuck invisible, frozen, missing control, or stuck as an NPC: recovers your story protagonist via PersChar and resets visibility, locks, and control.",
        [this]() { restore_character_failsafe(); }, "FAILSAFE"));
}

} // namespace vise_menu

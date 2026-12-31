# vise_core.dll: functions that pass on to VISE's own. VISE's hooks in the title lead to these, as on Windows, where they
# lead into vise_core.dll: plugins that share a hook with VISE look for that. Each has unwind data, so it is a function.
    .text
    .altmacro
    .macro entry n
    .p2align 4
    .seh_proc companion_entry_\n
companion_entry_\n:
    .seh_endprologue
    jmpq *companion_targets+8*\n(%rip)
    .seh_endproc
    .endm
    .p2align 4
    .globl companion_entries
companion_entries:
    .set i, 0
    .rept 256
    entry %i
    .set i, i+1
    .endr
    .data
    .p2align 3
    .globl companion_targets
companion_targets:
    .fill 256, 8, 0

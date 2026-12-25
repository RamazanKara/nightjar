// Frame generation's shared compute passes as they are in
// client/protocol/desktop-media/src/frame_gen (generate.py writes them), for vulkan_passes.cpp.
// The build adds that directory to the include path.
#if defined(__linux__) && defined(__ELF__)
.section .note.GNU-stack,"",%progbits
#endif

.macro pass name
    .globl  frame_gen_\name\()_spv
    .hidden frame_gen_\name\()_spv
    .globl  frame_gen_\name\()_spv_end
    .hidden frame_gen_\name\()_spv_end
    .balign 4
frame_gen_\name\()_spv:
    .incbin "\name\().spv"
frame_gen_\name\()_spv_end:
.endm

.section .rodata
    pass search
    pass cells
    pass hud
    pass middle
    pass fill
    pass errors
    pass gate
    pass finish
    pass compare

/* SPDX-License-Identifier: MIT
 *
 * The two things in a module that the console's linker looks for by place and not by name (switchbrew.org/wiki/NSO and
 * /Rtld): eight bytes at its very start, which lead to the table MOD0, and that table. All in it is counted from its own start.
 * And one question to the console's kernel that the system's library has no name for (switchbrew.org/wiki/SVC, QueryMemory). */

    .section .text.module_start, "ax", %progbits
    .globl  module_start
module_start:
    .word   0                               /* the older form. After most other numbers, newer linkers look for a version in the next word */
    .word   module_table - module_start

    .section .rodata.module_table, "a", %progbits
    .p2align 3
module_table:
    .ascii  "MOD0"
    .word   module_dynamic - module_table
    .word   module_zeros - module_table     /* what the linker fills with zeros */
    .word   module_zeros_end - module_table
    .word   module_unwind - module_table    /* .eh_frame_hdr */
    .word   module_unwind_end - module_table
    .word   module_record - module_table

    .section .bss.module_record, "aw", %nobits
    .p2align 4
module_record:                              /* the linker's own notes about this module */
    .zero   512

    .section .text.kernel_memory, "ax", %progbits
    .globl  kernel_memory
    .hidden kernel_memory
    .type   kernel_memory, %function
kernel_memory:                              /* u32 kernel_memory(Memory *out, u64 *page, const void *at) */
    str     x1, [sp, #-16]!
    svc     #0x06
    ldr     x2, [sp], #16
    str     x1, [x2]
    ret
    .size   kernel_memory, . - kernel_memory

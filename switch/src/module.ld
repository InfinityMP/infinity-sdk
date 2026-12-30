/* SPDX-License-Identifier: MIT
 *
 * How a module lies in the console's memory: code from 0 on, then what is only read, then what is written, each on pages of
 * its own. tools/nso.py turns the result into the file that the console loads, and checks it. */

ENTRY(module_start)

PHDRS
{
    code      PT_LOAD    FLAGS(5);      /* read, run */
    constants PT_LOAD    FLAGS(4);      /* read */
    variables PT_LOAD    FLAGS(6);      /* read, write */
    linking   PT_DYNAMIC FLAGS(6);
}

SECTIONS
{
    .text 0 :
    {
        KEEP(*(.text.module_start))
        *(.text .text.*)
        *(.plt .iplt)
    } :code

    .rodata ALIGN(4096) :
    {
        KEEP(*(.rodata.module_table))
        *(.rodata .rodata.*)
    } :constants
    .hash     : { *(.hash) }
    .gnu.hash : { *(.gnu.hash) }
    .dynsym   : { *(.dynsym) }
    .dynstr   : { *(.dynstr) }
    .rela.dyn : { *(.rela.dyn .rela.plt) }
    .eh_frame_hdr :
    {
        module_unwind = .;
        *(.eh_frame_hdr)
        module_unwind_end = .;
    }
    .eh_frame : { KEEP(*(.eh_frame)) }

    .dynamic ALIGN(4096) :
    {
        module_dynamic = .;
        *(.dynamic)
    } :variables :linking
    .got : { *(.got .got.plt) } :variables
    .data :
    {
        *(.data.rel.ro .data.rel.ro.*)
        *(.data .data.*)
    }
    .bss (NOLOAD) :
    {
        module_zeros = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        module_zeros_end = .;
    }

    .init_array : { *(.init_array .init_array.* .ctors) }
    /DISCARD/   : { *(.comment) *(.note .note.*) }
}

/* The console calls _init and nothing else. */
ASSERT(SIZEOF(.init_array) == 0, "code that runs by itself at the start: call it from _init instead")

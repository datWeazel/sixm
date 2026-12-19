ENTRY(menu_entry)
PHDRS
{
  text PT_LOAD FLAGS(7);
  constants PT_LOAD FLAGS(6);
  data PT_LOAD FLAGS(6);
  dynamic PT_DYNAMIC FLAGS(4);
  relocs PT_NULL FLAGS(4); /* M15b2: not loaded - the loader applies relocations from the ELF file */
}
SECTIONS
{
  . = 0;
  .text : { *(.text .text.*) } :text
  . = ALIGN(16);
  .data.rel.ro : { *(.data.rel.ro .data.rel.ro.*) *(.got .got.*) } :constants
  .rodata : { *(.rodata .rodata.*) } :constants
  . = ALIGN(64) /* M15b51: was 0x4000; one alloc+protect for the whole image */;
  .dynamic : { *(.dynamic) } :constants :dynamic
  . = ALIGN(64) /* M15b51: was 0x4000; one alloc+protect for the whole image */;
  .data : { *(.data .data.*) } :data
  .bss : { *(.bss .bss.* COMMON) } :data
  /* M15b2: symbol and relocation tables after .bss, outside every PT_LOAD: the image the loader allocates
     ends at .bss (M15b's loaded copy of .rela.dyn made it 0x11c000 and ps5debug's next alloc failed) */
  . = ALIGN(16);
  .dynsym : { *(.dynsym) } :relocs
  .gnu.hash : { *(.gnu.hash) } :relocs
  .hash : { *(.hash) } :relocs
  .dynstr : { *(.dynstr) } :relocs
  .rela.dyn : { *(.rela.dyn) } :relocs
  /DISCARD/ : { *(.comment) *(.eh_frame*) *(.note*) }
}
VERSION
{
  { global: memset; memcpy; local: *; };
}

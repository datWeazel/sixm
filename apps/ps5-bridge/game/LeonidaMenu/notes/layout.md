# Layout reconstruction

The common Flash/GFx value is 0x30 bytes; the shared temporary value is at 0x92000010a8 and the root object handle is at 0x9200001038. The extended area pointer is at 0x9200000800. Function arguments use the x86-64 ABI: floating-point coordinates occupy XMM registers independently of the integer arguments.

Game UI functions (names coordinated with Gfx): 0x214c170 UI_SET_MEMBER; 0x2149810 UI_GET_MEMBER; 0x214f9b0 UI_CREATE_OBJECT; 0x21516d0 UI_INVOKE_METHOD.

- `new_field` 0x15a80: creates a TextField, enables embedded fonts, hides it and adds it to the root. Calls CREATE_OBJECT, SET_MEMBER, INVOKE_METHOD. Fidelity: direct reconstruction.
- `position_text` 0x17630: counts non-text/non-heading page items through the selected item and overall, formats the count as right-aligned HTML and centers it. Calls page_items, get_item, html_c, center_text. Fidelity: direct reconstruction; count buffers and calls follow the original.
- `icons_layout` 0x18df0: positions background/header, toggle, submenu, font-check and separator icons and hides unused slots. Calls page_items, get_item, icon_put, SET_MEMBER. Fidelity: direct reconstruction; separator matching is pointer identity as in the binary.
- `pm_layout` 0x19280: positions paired marker arrows for visible choice rows and hides other arrows/markers. Calls page_items, get_item, pm_put, SET_MEMBER. Fidelity: direct reconstruction.
- `center_text` 0x19e00: sets x, width and HTML, measures textHeight and vertically centers it with a four-pixel margin. Calls SET_MEMBER and GET_MEMBER. Fidelity: direct reconstruction; malformed floating-point measurements (NaN) may differ in SIMD comparison details.
- `icon_put` 0x1c930: positions/scales one pre-created icon using its source dimensions and updates visibility only on change. Calls SET_MEMBER. Fidelity: direct reconstruction, including the original index-dependent width/height selection.
- `pm_put` 0x1cbd0: positions/scales a pre-created marker and updates cached visibility. Calls SET_MEMBER. Fidelity: direct reconstruction.

## Foundation requests

- `extern const uint16_t kIconW[7];` in tables.h (Tables confirmed).
- `int32_t page_items(int32_t page);` in pad.h and `get_item`/`html_c` declarations in items.h (provided by their owners).
- Remaining functions are owned by LayoutIcons and LayoutRows in separate source files; their modules must be included in the final build.

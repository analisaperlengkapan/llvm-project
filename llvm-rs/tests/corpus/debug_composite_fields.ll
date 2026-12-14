; @s comes first so that `!1` is numbered before the type that names it as
; its specification: C++ fails an assertion on a forward reference there
; (divergence D-0013).
@s = global i32 0, !type !0
@g = global i32 0, !type !1
!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "S")
!1 = !DICompositeType(tag: DW_TAG_array_type, size: 32, align: 64, num_extra_inhabitants: 7, specification: !0, enumKind: DW_APPLE_ENUM_KIND_Open, bitStride: !2)
!2 = !DIExpression()

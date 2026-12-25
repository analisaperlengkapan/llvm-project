; Attributes are kept in the order of Attribute::AttrKind, one of each kind,
; whatever order they are written in; `nofpclass` and the memory keywords are
; kept as masks.
declare align 8 noundef ptr @ret(ptr align 8 noundef "b"="1" "a" nonnull, i32 range(i32 0, 5) zeroext noundef, ptr align 8 align 16)
declare nofpclass(3) float @classes(float nofpclass(1) noundef, float nofpclass(qnan snan), float nofpclass(1023), float nofpclass(pinf zero ninf))
declare void @newer(ptr nofreeobj, ptr align 8 nofree writable) alwaysuniform likely_module_local sanitize_concurrency nofree cold
declare void @hex(ptr align u0x8 dereferenceable(u0x10), i8 range(i8 s0x80, u0x7F), ptr initializes((s0x0, u0x4)))
declare void @none(ptr) readnone
declare void @read(ptr) readonly nounwind
declare void @write(ptr) writeonly
declare void @arg(ptr) argmemonly readonly
declare void @inaccessible(ptr) inaccessiblememonly
declare void @both(ptr) inaccessiblemem_or_argmemonly writeonly memory(none)
declare void @disjoint(ptr) argmemonly inaccessiblememonly
declare void @group(ptr) #0

define void @calls(ptr align 8 noundef %p, float %x) {
  %r = call dereferenceable(4) align 8 noundef ptr @ret(ptr align 8 noundef "b" "a"="1" %p, i32 zeroext noundef range(i32 0, 5) 1, ptr %p) nounwind "z" cold "a"
  %c = call noundef nofpclass(516) float @classes(float nofpclass(1) noundef %x, float %x, float %x, float %x) readonly
  call void @group(ptr readonly noalias captures(none) align 4 %p) argmemonly
  ret void
}

attributes #0 = { "z" nounwind readonly argmemonly "a" cold }

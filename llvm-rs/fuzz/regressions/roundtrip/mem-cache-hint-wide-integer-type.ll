; RUN: not llvm-as -disable-output < %s 2>&1 | FileCheck %s
; The operand number of !mem.cache_hint came from an integer constant wider
; than 32 bits (i302): reading its sign shifted past the end of the value.

declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)

; CHECK: !mem.cache_hint operand number must be non-negative
define void @duplicate_key(ptr %p) {
  %v = load i32, ptr %p, !mem.cache_hint !{i302 0, !{
      !"nvvm.l1_eviction", !"first",
      !"nvvm.l1_eviction", !"last"}}
  ret void
}

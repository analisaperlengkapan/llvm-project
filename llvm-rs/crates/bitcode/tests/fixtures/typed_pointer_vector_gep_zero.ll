; ModuleID = 'typed_pointer_vector_gep_zero.bc'
source_filename = "typed_pointer_vector_gep_zero.bc"

define void @0(<2 x ptr> %0) {
  %2 = getelementptr { i32, i64 }, <2 x ptr> %0, i32 0, <2 x i32> zeroinitializer
  %3 = extractelement <2 x ptr> %2, i32 0
  %4 = load i32, ptr %3, align 4
  ret void
}

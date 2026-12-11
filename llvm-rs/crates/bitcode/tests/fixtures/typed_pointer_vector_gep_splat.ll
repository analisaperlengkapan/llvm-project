; ModuleID = 'typed_pointer_vector_gep_splat.bc'
source_filename = "typed_pointer_vector_gep_splat.bc"

define void @0(<2 x ptr> %0) {
  %2 = getelementptr { i32, i64 }, <2 x ptr> %0, i32 0, <2 x i32> splat (i32 1)
  %3 = extractelement <2 x ptr> %2, i32 0
  %4 = load i64, ptr %3, align 4
  ret void
}

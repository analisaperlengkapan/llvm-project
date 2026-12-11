; ModuleID = 'typed_pointer_load.bc'
source_filename = "typed_pointer_load.bc"

define void @0(ptr %0, ptr %1) {
  %3 = load ptr, ptr %1, align 4
  br label %5

4:                                                ; preds = %5
  ret void

5:                                                ; preds = %2
  %6 = load i32, ptr %3, align 4
  br label %4
}

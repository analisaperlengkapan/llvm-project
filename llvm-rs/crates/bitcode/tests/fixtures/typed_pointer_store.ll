; ModuleID = 'typed_pointer_store.bc'
source_filename = "typed_pointer_store.bc"

define void @0(ptr %0, ptr %1) {
  %3 = load ptr, ptr %1, align 4
  br label %5

4:                                                ; preds = %5
  store atomic i32 %6, ptr %3 seq_cst, align 4
  ret void

5:                                                ; preds = %2
  %6 = ptrtoint ptr %0 to i32
  br label %4
}

; ModuleID = 'typed_pointer_removed_constexprs_in_order.bc'
source_filename = "typed_pointer_removed_constexprs_in_order.bc"

@0 = global i32 0

define i32 @1(i32 %0) {
  %constexpr = or i32 ptrtoint (ptr @0 to i32), 1
  %2 = add i32 %0, %constexpr
  switch i32 %0, label %phi.constexpr [
    i32 1, label %phi.constexpr
  ]

phi.constexpr:                                    ; preds = %1, %1
  %constexpr1 = or i32 ptrtoint (ptr @0 to i32), 2
  %constexpr2 = or i32 ptrtoint (ptr @0 to i32), 3
  br label %3

3:                                                ; preds = %phi.constexpr
  %4 = phi i32 [ %constexpr1, %phi.constexpr ]
  %5 = phi i32 [ %constexpr2, %phi.constexpr ]
  %constexpr3 = or i32 ptrtoint (ptr @0 to i32), 4
  %6 = add i32 %4, %constexpr3
  %constexpr4 = or i32 ptrtoint (ptr @0 to i32), 5
  %constexpr5 = or i32 ptrtoint (ptr @0 to i32), 6
  %7 = add i32 %constexpr4, %constexpr5
  ret i32 %7
}

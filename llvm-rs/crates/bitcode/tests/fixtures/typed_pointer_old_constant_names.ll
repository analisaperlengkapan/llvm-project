; ModuleID = 'typed_pointer_old_constant_names.bc'
source_filename = "typed_pointer_old_constant_names.bc"

@0 = external global i8

define void @1(i32 %constexpr2) {
  %constexpr = mul i32 1, 2
  %constexpr13 = freeze i32 %constexpr
  %constexpr1 = or i32 1, 2
  %y = freeze i32 %constexpr1
  ret void
}

define void @2() {
  br label %phi.constexpr

phi.constexpr:                                    ; preds = %0
  %constexpr = mul i32 1, 2
  br label %1

1:                                                ; preds = %phi.constexpr
  %2 = phi i32 [ %constexpr, %phi.constexpr ]
  %3 = phi i32 [ 1, %phi.constexpr ]
  %constexpr1 = or i32 1, 2
  %4 = freeze i32 %constexpr1
  ret void
}

define void @3() {
  br label %phi.constexpr

phi.constexpr:                                    ; preds = %0
  %constexpr = mul i32 1, 2
  br label %1

1:                                                ; preds = %phi.constexpr
  %2 = phi i32 [ %constexpr, %phi.constexpr ]
  br label %3

3:                                                ; preds = %1
  %4 = phi i32 [ 1, %1 ]
  %constexpr2 = or i32 1, 2
  %5 = freeze i32 %constexpr2
  ret void
}

define void @4() {
  br label %phi.constexpr

phi.constexpr:                                    ; preds = %0
  %constexpr = mul i32 1, 2
  br label %1

1:                                                ; preds = %phi.constexpr, %1
  %2 = phi i32 [ %constexpr, %phi.constexpr ], [ 1, %1 ]
  br label %1
}

declare i32 @5(...)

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

declare i32 @2(...)

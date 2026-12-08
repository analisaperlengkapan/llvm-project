declare i32 @may_throw()
declare i32 @__gxx_personality_v0(...)

define i32 @f(i1 %c, i32 %a, i32 %b) personality ptr @__gxx_personality_v0 {
entry:
  br i1 %c, label %then, label %else, !branch !0

then:
  %p = phi i32 [ %a, %entry ], !phi !0
  br label %exit, !branch2 !0

else:
  %q = select i1 %c, i32 %a, i32 %b, !select !0
  br label %exit, !branch3 !0

exit:
  %r = invoke i32 @may_throw() to label %normal unwind label %lpad, !invoke !0

normal:
  ret i32 %r, !ret !0

lpad:
  %lp = landingpad { ptr, i32 } cleanup, !lp !0
  resume { ptr, i32 } %lp, !resume !0
}

!0 = !{!"attachment"}

; Call-site attribute groups on call, invoke, and callbr.
declare void @callee() #0
declare i32 @__gxx_personality_v0(...)

define void @f() personality ptr @__gxx_personality_v0 {
entry:
  invoke void @callee() #0 to label %normal unwind label %cleanup

normal:
  callbr void asm sideeffect "jmp ${0:l}", "!i"() #0 to label %done [label %other]

other:
  br label %done

done:
  ret void

cleanup:
  %lp = landingpad { ptr, i32 } cleanup
  resume { ptr, i32 } %lp
}
attributes #0 = { cold }

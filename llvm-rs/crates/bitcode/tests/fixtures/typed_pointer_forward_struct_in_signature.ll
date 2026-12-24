; ModuleID = 'typed_pointer_forward_struct_in_signature.bc'
source_filename = "typed_pointer_forward_struct_in_signature.bc"

%a = type { ptr }

@0 = external global %a

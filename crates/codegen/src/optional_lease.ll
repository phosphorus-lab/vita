; A missing weak symbol means the linked planet uses the baseline contract.
; Returning null makes the ordinary and early-return cleanup paths identical.
define internal ptr @__vita_optional_lease(ptr %promise, ptr %map) alwaysinline {
entry:
  %missing = icmp eq ptr %promise, null
  br i1 %missing, label %lease, label %transfer
lease:
  call void @__vita_cell_retain(ptr %map)
  ret ptr %map
transfer:
  ret ptr null
}

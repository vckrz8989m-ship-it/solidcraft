//! A whole-part CAM operation of steel keeps what it is cut from (`stock`: `kind` `blank` with
//! the `allowance` left on every edge, or `kind` `block` with its `size`; and `drilled`, the
//! diameter of the holes drilled first). Its cuts are planned when posting and are not saved.
//! Older designs need no transformation: a part without the field is not of steel and has no
//! stock. The last release refuses a design saved with this (the newer format number).

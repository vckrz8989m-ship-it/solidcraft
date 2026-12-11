//! A whole-part CAM operation can keep what is done with the inside of its openings
//! (`openings`: a point inside an opening and `leave` or `mill` each): cut round its edge with
//! the piece left where it lies, or milled away. Older designs need no transformation: a part
//! without the field tells no opening, and each is decided when the part is planned, by the piece
//! it would leave. The last release refuses a design saved with this (the newer format number).

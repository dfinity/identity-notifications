import Array "mo:core/Array";
import Blob "mo:core/Blob";
import Map "mo:core/Map";
import Principal "mo:core/Principal";
import Pauses "../src/Internal/Pauses";

let HOUR = 3_600_000_000_000;
let MINUTE = 60_000_000_000;

func user(n : Nat8) : Principal = Principal.fromBlob(Blob.fromArray([n, n, n, n]));

// A pause doubles every four days, up to a day.
do {
  var lengths : [Nat] = [];
  for (step in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9].values()) {
    lengths := lengths.concat([Pauses.pauseLength(0, step * Pauses.PAUSE_DOUBLING) / MINUTE])
  };
  assert lengths == [10, 20, 40, 80, 160, 320, 640, 1280, 1440, 1440];
  assert Pauses.pauseLength(0, Pauses.PAUSE_DOUBLING - 1) == Pauses.FIRST_PAUSE;
  assert Pauses.pauseLength(HOUR, 0) == Pauses.FIRST_PAUSE
};

// A refusal pauses the recipient, and a later one grows from the first.
do {
  let pauses = Pauses.empty();
  pauses.refuse(user(1), HOUR);
  assert pauses.isPaused(user(1), HOUR + Pauses.FIRST_PAUSE - 1);
  assert not pauses.isPaused(user(1), HOUR + Pauses.FIRST_PAUSE);
  assert not pauses.isPaused(user(2), HOUR);

  let later = HOUR + Pauses.PAUSE_DOUBLING;
  pauses.refuse(user(1), later);
  assert pauses.get(user(1)) == ?{
    firstRefusedAt = HOUR;
    endsAt = later + 2 * Pauses.FIRST_PAUSE
  };
  assert Pauses.size(pauses) == 1;
  assert pauses.byEnd.size() == 1
};

// `resume` ends a pause and does nothing twice; a resumed recipient starts over.
do {
  let pauses = Pauses.empty();
  pauses.refuse(user(1), HOUR);
  pauses.resume(user(1));
  pauses.resume(user(1));
  pauses.resume(user(2));
  assert not pauses.isPaused(user(1), HOUR);
  assert Pauses.size(pauses) == 0;
  assert pauses.byEnd.size() == 0;

  pauses.refuse(user(1), 2 * HOUR);
  switch (pauses.get(user(1))) {
    case (?pause) assert pause.firstRefusedAt == 2 * HOUR;
    case null assert false
  }
};

// A full map makes room with the pause that ends soonest.
do {
  let pauses = Pauses.empty();
  pauses.refuse(user(1), HOUR);
  pauses.refuse(user(2), 2 * HOUR);
  pauses.refuse(user(1), 3 * HOUR);

  pauses.refuseWithin(user(3), 4 * HOUR, 2);

  assert Pauses.size(pauses) == 2;
  assert pauses.get(user(2)) == null;
  assert pauses.get(user(1)) != null;
  assert pauses.get(user(3)) != null
}

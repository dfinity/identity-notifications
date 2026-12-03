import LaneQueue "../src/Internal/LaneQueue";
import Nat "mo:core/Nat";
import Array "mo:core/Array";

// Items are (lane, deadline), keyed by their deadline; within a lane the
// soonest deadline leads.
type Item = { lane : Nat; deadline : Nat };

func add(q : LaneQueue.State<Nat, Item>, lane : Nat, deadline : Nat) = q.add<Nat, Item>(lane, deadline, { lane; deadline }, Nat.compare);

func take(q : LaneQueue.State<Nat, Item>, weights : [Nat], count : Nat) : [Item] = q.take<Nat, Item>(weights, count, Nat.compare);

func lanesOf(items : [Item]) : [Nat] = items.map<Item, Nat>(func(i) = i.lane);

// Within a lane, the soonest deadline comes out first.
do {
  let q = LaneQueue.empty<Nat, Item>(1);
  add(q, 0, 30);
  add(q, 0, 10);
  add(q, 0, 20);

  let out = take(q, [1], 3);
  assert out.map<Item, Nat>(func(i) = i.deadline) == [10, 20, 30];
  assert q.size() == 0
};

// Weights decide the mix: 2:1 gives two of lane 0 per one of lane 1.
do {
  let q = LaneQueue.empty<Nat, Item>(2);
  for (i in Nat.range(0, 6)) { add(q, 0, i) };
  for (i in Nat.range(0, 6)) { add(q, 1, i) };

  assert lanesOf(take(q, [2, 1], 6)) == [0, 0, 1, 0, 0, 1]
};

// An empty lane donates its turns instead of holding slots open.
do {
  let q = LaneQueue.empty<Nat, Item>(3);
  for (i in Nat.range(0, 4)) { add(q, 2, i) };

  let out = take(q, [8, 4, 1], 4);
  assert lanesOf(out) == [2, 2, 2, 2]
};

// A high-weight lane cannot starve a low one: the low lane still moves.
do {
  let q = LaneQueue.empty<Nat, Item>(2);
  for (i in Nat.range(0, 100)) { add(q, 0, i) };
  for (i in Nat.range(0, 100)) { add(q, 1, i) };

  let out = take(q, [8, 1], 27);
  var low = 0;
  for (item in out.values()) { if (item.lane == 1) low += 1 };
  assert low == 3
};

// Taking more than there is drains what exists and stops.
do {
  let q = LaneQueue.empty<Nat, Item>(2);
  add(q, 0, 1);
  add(q, 1, 1);

  assert take(q, [4, 4], 100).size() == 2;
  assert q.size() == 0;
  assert take(q, [4, 4], 10).size() == 0
};

// An item can be taken out by its key wherever it stands in its lane.
do {
  let q = LaneQueue.empty<Nat, Item>(1);
  add(q, 0, 10);
  add(q, 0, 20);
  add(q, 0, 30);

  q.remove<Nat, Item>(0, 20, Nat.compare);

  assert take(q, [1], 3).map<Item, Nat>(func(i) = i.deadline) == [10, 30]
}

import Array "mo:core/Array";
import List "mo:core/List";
import Map "mo:core/Map";
import Order "mo:core/Order";

/// A queue whose items sit in lanes and are taken from them in weighted
/// cycles, so no lane starves however busy another one is.
///
/// Within a lane, items are ordered by a key, and the smallest key leads its
/// lane. The lane an item belongs to and its key are the caller's, which keeps
/// `State` plain data and therefore stable across upgrades, and lets the
/// caller take any item out by its key, not only the one that leads.
module {

  public type State<K, V> = {
    lanes : [Map.Map<K, V>]
  };

  public func empty<K, V>(laneCount : Nat) : State<K, V> = {
    lanes = Array.tabulate<Map.Map<K, V>>(
      laneCount,
      func(_) = Map.empty<K, V>()
    )
  };

  public func add<K, V>(
    self : State<K, V>,
    lane : Nat,
    key : K,
    item : V,
    compare : (K, K) -> Order.Order
  ) {
    self.lanes[lane].add(compare, key, item)
  };

  public func remove<K, V>(
    self : State<K, V>,
    lane : Nat,
    key : K,
    compare : (K, K) -> Order.Order
  ) {
    self.lanes[lane].remove(compare, key)
  };

  public func size<K, V>(self : State<K, V>) : Nat {
    var total = 0;
    var lane = 0;
    while (lane < self.lanes.size()) {
      total += self.lanes[lane].size();
      lane += 1
    };
    total
  };

  public func laneSize<K, V>(self : State<K, V>, lane : Nat) : Nat {
    self.lanes[lane].size()
  };

  /// Up to `count` items, taking `weights[lane]` from each lane per cycle and
  /// moving on when a lane runs dry, so an empty lane donates its turns rather
  /// than holding a slot open.
  public func take<K, V>(
    self : State<K, V>,
    weights : [Nat],
    count : Nat,
    compare : (K, K) -> Order.Order
  ) : [V] {
    let taken = List.empty<V>();

    label cycles loop {
      var progressed = false;
      var lane = 0;

      while (lane < self.lanes.size()) {
        var turn = 0;
        label turns while (turn < weights[lane]) {
          if (taken.size() >= count) break cycles;
          switch (self.lanes[lane].minEntry()) {
            case (?(key, item)) {
              self.lanes[lane].remove(compare, key);
              taken.add(item);
              progressed := true
            };
            case null break turns
          };
          turn += 1
        };
        lane += 1
      };

      if (not progressed) break cycles
    };

    taken.toArray()
  }
}

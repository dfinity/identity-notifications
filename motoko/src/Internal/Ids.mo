import Blob "mo:core/Blob";
import Nat "mo:core/Nat";
import Nat64 "mo:core/Nat64";
import Nat8 "mo:core/Nat8";
import Principal "mo:core/Principal";
import Text "mo:core/Text";
import Iter "mo:core/Iter";
import Sha256 "mo:sha2/Sha256";

/// Notification ids, which Internet Identity scopes to the recipient and the
/// sending canister.
///
/// A keyed id is derived, not remembered: the same `(recipient, key)` always
/// yields the same id, so an update supersedes its predecessor even after an
/// upgrade or a sweep.
module {

  /// Separates derived ids from counter ids, so the two spaces cannot collide.
  let KEYED : Nat64 = 0x8000_0000_0000_0000;

  public func keyed(recipient : Principal, key : Text) : Nat64 {
    // The recipient is length-prefixed so that no pair of (recipient, key)
    // can be spelled two ways and land on one id.
    let who = recipient.toBlob().toArray();
    let what = key.encodeUtf8().toArray();
    let digest = Sha256.fromIter(
      #sha256,
      Iter.singleton(who.size().toNat8()).concat(
        who.values().concat(what.values())
      )
    );
    KEYED | (leading64(digest) & (KEYED - 1))
  };

  /// `next` as an id of the keyless space, which wraps within it.
  public func keyless(next : Nat64) : Nat64 {
    next & (KEYED - 1)
  };

  func leading64(digest : Blob) : Nat64 {
    let bytes = digest.toArray();
    var value : Nat64 = 0;
    var i = 0;
    while (i < 8) {
      value := (value << 8) | bytes[i].toNat().toNat64();
      i += 1
    };
    value
  }
}

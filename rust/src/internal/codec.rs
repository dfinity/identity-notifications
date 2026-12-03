//! CBOR encodings for the stored fields whose types minicbor does not know:
//! a principal as its bytes, an optional one as its bytes or null, and a candid `nat` or `int` as the bytes of its
//! LEB128 or signed LEB128 encoding, so a number of any size round-trips.

/// A principal, as the bytes it is made of.
pub mod principal {
    use candid::Principal;
    use minicbor::{
        decode::Error as DecodeError, encode::Error as EncodeError, encode::Write, Decoder, Encoder,
    };

    pub fn encode<Context, Writer: Write>(
        principal: &Principal,
        encoder: &mut Encoder<Writer>,
        _context: &mut Context,
    ) -> Result<(), EncodeError<Writer::Error>> {
        encoder.bytes(principal.as_slice())?;
        Ok(())
    }

    pub fn decode<Context>(
        decoder: &mut Decoder<'_>,
        _context: &mut Context,
    ) -> Result<Principal, DecodeError> {
        Principal::try_from_slice(decoder.bytes()?)
            .map_err(|_| DecodeError::message("not a principal"))
    }
}

/// An optional principal, as the bytes it is made of or null.
pub mod principal_option {
    use candid::Principal;
    use minicbor::{
        data::Type, decode::Error as DecodeError, encode::Error as EncodeError, encode::Write,
        Decoder, Encoder,
    };

    pub fn encode<Context, Writer: Write>(
        principal: &Option<Principal>,
        encoder: &mut Encoder<Writer>,
        context: &mut Context,
    ) -> Result<(), EncodeError<Writer::Error>> {
        match principal {
            Some(principal) => super::principal::encode(principal, encoder, context),
            None => {
                encoder.null()?;
                Ok(())
            }
        }
    }

    pub fn decode<Context>(
        decoder: &mut Decoder<'_>,
        context: &mut Context,
    ) -> Result<Option<Principal>, DecodeError> {
        if decoder.datatype()? == Type::Null {
            decoder.null()?;
            return Ok(None);
        }
        super::principal::decode(decoder, context).map(Some)
    }
}

/// A candid `nat`, as its LEB128 encoding.
pub mod nat {
    use candid::Nat;
    use minicbor::{
        decode::Error as DecodeError, encode::Error as EncodeError, encode::Write, Decoder, Encoder,
    };

    pub fn encode<Context, Writer: Write>(
        nat: &Nat,
        encoder: &mut Encoder<Writer>,
        _context: &mut Context,
    ) -> Result<(), EncodeError<Writer::Error>> {
        let mut leb128 = Vec::new();
        nat.encode(&mut leb128)
            .expect("a nat encodes into a vector");
        encoder.bytes(&leb128)?;
        Ok(())
    }

    pub fn decode<Context>(
        decoder: &mut Decoder<'_>,
        _context: &mut Context,
    ) -> Result<Nat, DecodeError> {
        let mut leb128 = decoder.bytes()?;
        Nat::decode(&mut leb128).map_err(|_| DecodeError::message("not a nat"))
    }
}

/// A candid `int`, as its signed LEB128 encoding.
pub mod int {
    use candid::Int;
    use minicbor::{
        decode::Error as DecodeError, encode::Error as EncodeError, encode::Write, Decoder, Encoder,
    };

    pub fn encode<Context, Writer: Write>(
        int: &Int,
        encoder: &mut Encoder<Writer>,
        _context: &mut Context,
    ) -> Result<(), EncodeError<Writer::Error>> {
        let mut sleb128 = Vec::new();
        int.encode(&mut sleb128)
            .expect("an int encodes into a vector");
        encoder.bytes(&sleb128)?;
        Ok(())
    }

    pub fn decode<Context>(
        decoder: &mut Decoder<'_>,
        _context: &mut Context,
    ) -> Result<Int, DecodeError> {
        let mut sleb128 = decoder.bytes()?;
        Int::decode(&mut sleb128).map_err(|_| DecodeError::message("not an int"))
    }
}

//! Hexadecimal text of hashes.

/// The digits of lower-case hexadecimal notation, by value.
const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Lower-case hexadecimal text of the bytes, two characters per byte.
pub(crate) fn to_hex(bytes: &[u8]) -> String
{
	let mut text = String::with_capacity(bytes.len() * 2);

	for byte in bytes
	{
		text.push(char::from(DIGITS[usize::from(byte >> 4)]));
		text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
	}

	text
}

#[cfg(test)]
mod tests
{
	use super::to_hex;

	#[test]
	fn bytes_become_two_lower_case_digits_each()
	{
		assert_eq!(to_hex(&[]), "");
		assert_eq!(to_hex(&[0x00, 0x09, 0x0a, 0xab, 0xff]), "00090aabff");
	}
}

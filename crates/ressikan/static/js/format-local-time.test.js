import assert from 'node:assert/strict';
import { test } from 'node:test';

import { formatLocalTime } from './format-local-time.js';

test( 'A time is shown in the given language and time zone', () =>
{
	const date = new Date( '2026-11-30T17:03:48Z' );

	assert.strictEqual(
		formatLocalTime( date, {
			locales: 'en-GB',
			timeZone: 'UTC',
		} ),
		'30 Nov 2026, 17:03',
	);
	assert.strictEqual(
		formatLocalTime( date, {
			locales: 'en-GB',
			timeZone: 'Asia/Tokyo',
		} ),
		'1 Dec 2026, 02:03',
	);
	assert.strictEqual(
		formatLocalTime( date, {
			locales: 'de',
			timeZone: 'Europe/Berlin',
		} ),
		'30.11.2026, 18:03',
	);
} );

test( 'Without options the language and the time zone of the environment are used', () =>
{
	const date = new Date( '2026-11-30T17:03:48Z' );
	const expected = new Intl.DateTimeFormat( undefined, {
		dateStyle: 'medium',
		timeStyle: 'short',
	} ).format( date );

	assert.strictEqual( formatLocalTime( date ), expected );
} );

test( 'An invalid date has no text', () =>
{
	assert.strictEqual( formatLocalTime( new Date( 'not a date' ) ), null );
	assert.strictEqual( formatLocalTime( new Date( Number.NaN ) ), null );
} );

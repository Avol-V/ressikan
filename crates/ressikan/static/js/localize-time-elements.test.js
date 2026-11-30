import assert from 'node:assert/strict';
import { test } from 'node:test';

import { localizeTimeElements } from './localize-time-elements.js';

const options = {
	locales: 'en-GB',
	timeZone: 'Asia/Tokyo',
};

test( 'The text of each element becomes the local time of its moment', () =>
{
	const elements = [
		{
			dateTime: '2026-11-30T17:03:48Z',
			textContent: '2026-11-30 17:03 UTC',
		},
		{
			dateTime: '2026-01-01T00:00:00Z',
			textContent: '2026-01-01 00:00 UTC',
		},
	];

	localizeTimeElements( elements, options );

	assert.deepStrictEqual(
		elements.map( ( element ) => element.textContent ),
		[ '1 Dec 2026, 02:03', '1 Jan 2026, 09:00' ],
	);
	// The machine-readable moment is not touched
	assert.strictEqual( elements[0]?.dateTime, '2026-11-30T17:03:48Z' );
} );

test( 'An element without a point in time keeps its text', () =>
{
	const elements = [
		{
			dateTime: '',
			textContent: 'some day',
		},
		{
			dateTime: 'PT3M35S',
			textContent: '3:35',
		},
	];

	localizeTimeElements( elements, options );

	assert.deepStrictEqual(
		elements.map( ( element ) => element.textContent ),
		[ 'some day', '3:35' ],
	);
} );

test( 'Any iterable of elements is accepted, an empty one too', () =>
{
	const element = {
		dateTime: '2026-11-30T17:03:48Z',
		textContent: '2026-11-30 17:03 UTC',
	};

	localizeTimeElements( new Set( [ element ] ), options );
	localizeTimeElements( [], options );

	assert.strictEqual( element.textContent, '1 Dec 2026, 02:03' );
} );

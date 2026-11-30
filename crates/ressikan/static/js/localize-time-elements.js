import { formatLocalTime } from './format-local-time.js';

/**
 * The part of a `<time>` element that is read and written here. A test can
 * pass a plain object instead of an element.
 *
 * @typedef {Pick<HTMLTimeElement, 'dateTime' | 'textContent'>} TimeElement
 */

/**
 * Replaces the text of `<time>` elements with the same moment in the language
 * and the time zone of the reader.
 *
 * The server writes the time in UTC, because it does not know where the
 * reader is. An element whose `datetime` is not a point in time keeps its
 * text.
 *
 * @param {Iterable<TimeElement>} elements
 * @param {import( './format-local-time.js' ).LocalTimeOptions} [options]
 * @returns {void}
 */
export function localizeTimeElements( elements, options = {} )
{
	for ( const element of elements )
	{
		const text = formatLocalTime( new Date( element.dateTime ), options );

		if ( text !== null )
		{
			element.textContent = text;
		}
	}
}

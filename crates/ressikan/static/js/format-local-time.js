/**
 * How a time is shown.
 *
 * @typedef {{
 * 	locales?: Intl.LocalesArgument,
 * 	timeZone?: string,
 * }} LocalTimeOptions
 *
 * `locales` is the language of the text; by default it is the language of the
 * browser. `timeZone` is an IANA time zone name; by default it is the time
 * zone of the browser.
 */

/**
 * Formats a point in time as a date with a time of day, in the language and
 * the time zone of the reader.
 *
 * @param {Date} date
 * @param {LocalTimeOptions} [options]
 * @returns {string | null} The text, or `null` if the date is not valid.
 */
export function formatLocalTime( date, options = {} )
{
	if ( Number.isNaN( date.getTime() ) )
	{
		return null;
	}

	const formatter = new Intl.DateTimeFormat( options.locales, {
		dateStyle: 'medium',
		timeStyle: 'short',
		timeZone: options.timeZone,
	} );

	return formatter.format( date );
}

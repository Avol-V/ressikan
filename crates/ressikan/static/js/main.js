/*
 * The entry point of the scripts of a page. The page works without it; this
 * only adds what the server cannot know.
 */

import { localizeTimeElements } from './localize-time-elements.js';

/** Marks the `<time>` elements whose text is a moment written in UTC. */
const LOCAL_TIME_SELECTOR = 'time[datetime][data-local-time]';

localizeTimeElements(
	/** @type {NodeListOf<HTMLTimeElement>} */ (document.querySelectorAll( LOCAL_TIME_SELECTOR )),
);

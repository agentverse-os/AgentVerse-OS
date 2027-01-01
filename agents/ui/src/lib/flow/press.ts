/** What is pressed and is not a button — a card, a "+", a row with a look of its own: a real button is centred, 44 px high under a finger and framed by two of the
 *  schemes. Enter and the space bar press it as they press a button. */
export const pressed = (act: () => void) => (e: KeyboardEvent) => { if ((e.key === 'Enter' || e.key === ' ') && e.target === e.currentTarget) { e.preventDefault(); act(); } };

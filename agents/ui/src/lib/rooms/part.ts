// The rooms' own part of the app, brought by roomsLite.ts `loadRooms` when a room or the form of a new one is opened: their styles, their words, the two views.
// The three parts of the second step have their styles in files of their own, behind those of the room: "Room", "Schedule", "Files".
import './room.css';
import './edit.css';
import './jobs.css';
import './files.css';
import './say';
import RoomForm from './RoomForm.svelte';
import RoomView from './RoomView.svelte';
import type { RoomsPart } from '../roomsLite';
export const part: RoomsPart = { RoomView, RoomForm };

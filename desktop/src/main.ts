import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';
import './schemes.css';
mount(App, { target: document.getElementById('app')! });

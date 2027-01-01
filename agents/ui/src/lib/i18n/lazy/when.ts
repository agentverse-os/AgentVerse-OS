import { defineMessages } from '../define';

// When something goes by itself: the words of the picker (ui/WhenPick.svelte), of a schedule and of its times (when.ts, which adds them to the dictionaries). They
// were the workflows' and keep their keys: flows.ts takes them in whole, the rooms have these alone. "Once" and what is said of it no workflow shows.
export default defineMessages({
  en: {
    'fl.f.how': 'When it begins', 'fl.f.often': 'How often', 'fl.f.daily': 'every day', 'fl.f.weekdays': 'on weekdays', 'fl.f.weekend': 'at weekends', 'fl.f.weekly': 'once a week', 'fl.f.hourly': 'every hour', 'fl.f.once': 'once', 'fl.f.own': 'a schedule of your own',
    'fl.f.time': 'Time', 'fl.f.date': 'Date', 'fl.f.day': 'Day of the week', 'fl.f.minute': 'Minute', 'fl.f.cron': 'Minute, hour, day, month, weekday', 'fl.f.zone': 'On the clock of {zone}',
    'fl.at.today': 'today at {time}', 'fl.at.tomorrow': 'tomorrow at {time}', 'fl.at.date': '{date} at {time}', 'fl.z.next': '{first}, then {rest}', 'fl.z.whenOn': 'once it is on: {next}', 'fl.z.noTime': 'give a date and a time', 'fl.z.past': 'that time has passed already', 'fl.z.far': 'no further than {n} days ahead', 'fl.z.time': 'give a time', 'fl.z.minute': 'a minute is 0 to 59',
    'fl.cron.weekly': '{day} at {t}', 'fl.cron.d0': 'Sundays', 'fl.cron.d1': 'Mondays', 'fl.cron.d2': 'Tuesdays', 'fl.cron.d3': 'Wednesdays', 'fl.cron.d4': 'Thursdays', 'fl.cron.d5': 'Fridays', 'fl.cron.d6': 'Saturdays',
  },
  ru: {
    'fl.f.how': 'Когда начинается', 'fl.f.often': 'Как часто', 'fl.f.daily': 'каждый день', 'fl.f.weekdays': 'по будням', 'fl.f.weekend': 'по выходным', 'fl.f.weekly': 'раз в неделю', 'fl.f.hourly': 'каждый час', 'fl.f.once': 'один раз', 'fl.f.own': 'своё расписание',
    'fl.f.time': 'Время', 'fl.f.date': 'Дата', 'fl.f.day': 'День недели', 'fl.f.minute': 'Минута', 'fl.f.cron': 'Минута, час, день, месяц, день недели', 'fl.f.zone': 'По часам: {zone}',
    'fl.at.today': 'сегодня в {time}', 'fl.at.tomorrow': 'завтра в {time}', 'fl.at.date': '{date} в {time}', 'fl.z.next': '{first}, потом {rest}', 'fl.z.whenOn': 'когда включите: {next}', 'fl.z.noTime': 'укажите дату и время', 'fl.z.past': 'это время уже прошло', 'fl.z.far': 'не дальше {n} дней', 'fl.z.time': 'укажите время', 'fl.z.minute': 'минута — от 0 до 59',
    'fl.cron.weekly': '{day} в {t}', 'fl.cron.d0': 'по воскресеньям', 'fl.cron.d1': 'по понедельникам', 'fl.cron.d2': 'по вторникам', 'fl.cron.d3': 'по средам', 'fl.cron.d4': 'по четвергам', 'fl.cron.d5': 'по пятницам', 'fl.cron.d6': 'по субботам',
  },
  uk: {
    'fl.f.how': 'Коли починається', 'fl.f.often': 'Як часто', 'fl.f.daily': 'щодня', 'fl.f.weekdays': 'у будні', 'fl.f.weekend': 'у вихідні', 'fl.f.weekly': 'раз на тиждень', 'fl.f.hourly': 'щогодини', 'fl.f.once': 'один раз', 'fl.f.own': 'свій розклад',
    'fl.f.time': 'Час', 'fl.f.date': 'Дата', 'fl.f.day': 'День тижня', 'fl.f.minute': 'Хвилина', 'fl.f.cron': 'Хвилина, година, день, місяць, день тижня', 'fl.f.zone': 'За годинником: {zone}',
    'fl.at.today': 'сьогодні о {time}', 'fl.at.tomorrow': 'завтра о {time}', 'fl.at.date': '{date} о {time}', 'fl.z.next': '{first}, потім {rest}', 'fl.z.whenOn': 'коли ввімкнете: {next}', 'fl.z.noTime': 'вкажіть дату й час', 'fl.z.past': 'цей час уже минув', 'fl.z.far': 'не далі ніж за {n} днів', 'fl.z.time': 'вкажіть час', 'fl.z.minute': 'хвилина — від 0 до 59',
    'fl.cron.weekly': '{day} о {t}', 'fl.cron.d0': 'щонеділі', 'fl.cron.d1': 'щопонеділка', 'fl.cron.d2': 'щовівторка', 'fl.cron.d3': 'щосереди', 'fl.cron.d4': 'щочетверга', 'fl.cron.d5': 'щоп’ятниці', 'fl.cron.d6': 'щосуботи',
  },
  es: {
    'fl.f.how': 'Cuándo empieza', 'fl.f.often': 'Con qué frecuencia', 'fl.f.daily': 'cada día', 'fl.f.weekdays': 'los días laborables', 'fl.f.weekend': 'los fines de semana', 'fl.f.weekly': 'una vez por semana', 'fl.f.hourly': 'cada hora', 'fl.f.once': 'una vez', 'fl.f.own': 'un horario propio',
    'fl.f.time': 'Hora', 'fl.f.date': 'Fecha', 'fl.f.day': 'Día de la semana', 'fl.f.minute': 'Minuto', 'fl.f.cron': 'Minuto, hora, día, mes, día de la semana', 'fl.f.zone': 'Según el reloj de {zone}',
    'fl.at.today': 'hoy a las {time}', 'fl.at.tomorrow': 'mañana a las {time}', 'fl.at.date': '{date} a las {time}', 'fl.z.next': '{first}, luego {rest}', 'fl.z.whenOn': 'cuando lo enciendas: {next}', 'fl.z.noTime': 'indica la fecha y la hora', 'fl.z.past': 'esa hora ya pasó', 'fl.z.far': 'como máximo a {n} días', 'fl.z.time': 'indica la hora', 'fl.z.minute': 'el minuto va de 0 a 59',
    'fl.cron.weekly': '{day} a las {t}', 'fl.cron.d0': 'los domingos', 'fl.cron.d1': 'los lunes', 'fl.cron.d2': 'los martes', 'fl.cron.d3': 'los miércoles', 'fl.cron.d4': 'los jueves', 'fl.cron.d5': 'los viernes', 'fl.cron.d6': 'los sábados',
  },
});

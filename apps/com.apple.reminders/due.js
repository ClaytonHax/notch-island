var R = Application('Reminders');
var end = new Date(); end.setHours(23, 59, 59, 0);
var rs = R.reminders.whose({ completed: false, dueDate: { _lessThan: end } });
JSON.stringify([{ count: rs.id().length }]);

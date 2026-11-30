# Fuel and water

[← Back to the README](../README.md)

Press `a` from the waiting dashboard to log one meal, a whole day of meals, or
today's plain-water intake.

## Meals and nutrition

Describe a single meal or paste a timeline containing several meals. Press
Enter to submit it. Svarog reviews a multi-meal description and saves each time
block as a separate meal.

Meal parsing uses `gpt-6-luna` through the selected Codex or OpenAI
recommender to estimate calories, protein, carbohydrates, fat, fiber, sugar,
sodium, and potassium. The Local recommender disables meal submission because
it does not parse natural-language food descriptions.

Natural-language dates are supported. Without a date, meals default to today.
Meal words without a clock time get that meal's usual time (breakfast 08:00,
brunch 11:00, lunch 13:00, snack 16:00, dinner 19:00). An all-future
multi-meal timeline entered before 04:00 local time is inferred as yesterday.

### Food rules

A line that says what a food always is, rather than what you ate, is saved as a
food rule instead of being logged: "the coffee is always with 80 ml of milk
3.2%", "I always take my coffee with 2 sugars", "my protein shake is 300 ml
milk and 1 scoop whey". The review screen shows the rules it found; they are
saved with the meals when you press Enter. Later meals that mention the food are
logged as the rule says, so "2 coffees at 9 and 14" becomes two coffees with
80 ml of milk each. List or remove rules with `svarog fuel-rules list` and
`svarog fuel-rules remove coffee`.

Only the current description, local date and time, timezone, unit-system
preference, and your saved food rules (their text only) are sent when you
explicitly submit a meal. Previous fuel entries are never included. See [Data and privacy](data-and-privacy.md) for the broader
recommender data flow.

## Meals from photos

Attach up to 10 photos of what you ate. Svarog reads them with `gpt-6-luna`,
lists each meal's ingredients with estimated grams, and then sends that list
through the same text parser described above, so you review the result before
anything is saved.

Each meal is logged at the time its photo was taken, read from the photo's
own metadata (EXIF), unless your note gives a time for it. Photos older than a
week or dated in the future fall back to the note or the current time. Photos
taken more than 5 minutes apart are separate meals, so a day of photos becomes a
day of meals; your note's lines are matched to the photos they describe, and a
photo the note does not mention is logged from the photo alone. The capture
time is read locally and only that time is sent with the photo.

- Press `Ctrl+V` in the meal box to attach a copied image, or image files
  copied in Finder or a Linux file manager. On Linux it needs `wl-paste`
  (Wayland) or `xclip` (X11).
- Drag image files into the terminal, or paste their paths, to attach them.
- Supported formats are PNG, JPEG, HEIC, WebP, and GIF, up to 20 MB each.
  Before sending, each photo is converted to a JPEG no larger than 1080 px on
  its long side, using `sips` on macOS or ImageMagick (or libheif for HEIC) on
  Linux. Without those tools, HEIC photos can't be sent and other photos are
  sent unchanged.
- Press Backspace while the text box is empty to remove the last photo.

Any text you type goes along as a note, for example `yesterday dinner, ate
half`, so dates, times, and portion hints still apply. Photos are sent to the
selected Codex or OpenAI backend only when you submit. The saved entry keeps
the generated text description, not the photos.

## Water

Plain-water tracking is always local. Use `+` or `=` and `-` to adjust today's
total by 200 ml or 8 US fluid ounces, depending on your selected unit system.

## Review your history

Select Fuel on the waiting dashboard and press Enter to open its statistics.
The view summarizes calories, macros, hydration, and weight trend using your
selected units.

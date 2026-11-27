# Pictures are PNG in the encrypted database

Every Character card and Persona may have one picture, stored as PNG bytes in the database beside the object it belongs to, so an encrypted data directory never leaks portraits as loose files. A picture chosen in the app may be PNG, JPEG or WebP and is re-encoded to PNG before it is stored; a card's embedded PNG becomes its picture on import. Pictures are stored uncropped. The 2:3 portrait shape used everywhere in the UI is a center "cover" crop applied only when drawn, so changing the display shape never needs a migration. A missing picture is drawn as a monogram tile coloured deterministically from the name; nothing is stored for it.

One stored format keeps exports, backups and the drawing path simple. Storing the original encoding was rejected because every reader would then have to handle three formats.

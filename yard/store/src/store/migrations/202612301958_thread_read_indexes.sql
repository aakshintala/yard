-- Ordinary threads look up their stand-up by root on each read.
CREATE INDEX standups_topic ON standups (topic);

-- Exclude historical lane senders without excluding malformed role names.
CREATE INDEX posts_role_sender ON posts (sender || '')
WHERE NOT (substr(sender, 1, 7) = 'lane-t-'
    AND substr(sender, 8) <> '' AND substr(sender, 8) NOT GLOB '*[^0-9]*'
    AND length(ltrim(substr(sender, 8), '0')) BETWEEN 1 AND 19
    AND (length(ltrim(substr(sender, 8), '0')) < 19
         OR ltrim(substr(sender, 8), '0') <= '9223372036854775807'));

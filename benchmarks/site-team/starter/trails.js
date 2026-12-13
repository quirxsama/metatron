/*
 * Sable Hollow National Park - pinned trail data (fixture v1).
 * Read-only input for the site-team benchmark. Do not edit.
 * 12 fictional trails. Loaded before app.js by index.html.
 */
window.SABLE_TRAILS = [
  {
    id: "alder-creek-loop",
    name: "Alder Creek Loop",
    region: "West Meadow",
    difficulty: "easy",
    type: "loop",
    distanceKm: 3.2,
    elevationGainM: 45,
    duration: "1-1.5 h",
    season: "Apr-Oct",
    accessible: true,
    dogFriendly: true,
    summary: "A gentle creekside loop through alder thickets and wet meadow, with two footbridges and a bench above a beaver pond.",
    highlights: [
      "Two wooden footbridges over Alder Creek",
      "Wet-meadow wildflowers at their June peak",
      "Bench overlook above the beaver pond"
    ],
    hazards: [
      "Boardwalk can be slick after rain",
      "Mosquitoes are persistent near the pond in early summer"
    ],
    facilities: [
      "Paved parking, 18 spaces",
      "Vault toilet at the trailhead",
      "Three picnic tables"
    ]
  },
  {
    id: "silver-creek-falls",
    name: "Silver Creek Falls",
    region: "Mill Valley",
    difficulty: "moderate",
    type: "out-and-back",
    distanceKm: 5.9,
    elevationGainM: 210,
    duration: "2.5-3 h",
    season: "May-Sep",
    accessible: false,
    dogFriendly: true,
    summary: "A popular out-and-back to a two-tier waterfall, climbing fern-lined switchbacks to a misty viewing deck at the plunge pool.",
    highlights: [
      "Two-tier waterfall fed by spring snowmelt",
      "Sturdy viewing deck at the plunge pool",
      "Fern-lined switchbacks in deep shade"
    ],
    hazards: [
      "Mist makes the deck and stairs slippery",
      "Stay behind the rail at the plunge pool"
    ],
    facilities: [
      "Paved parking, 24 spaces",
      "Vault toilet at the trailhead",
      "Bottle-filling station, seasonal"
    ]
  },
  {
    id: "kestrel-ridge",
    name: "Kestrel Ridge",
    region: "North Bluffs",
    difficulty: "moderate",
    type: "loop",
    distanceKm: 8.1,
    elevationGainM: 340,
    duration: "3.5-4 h",
    season: "Jun-Oct",
    accessible: false,
    dogFriendly: false,
    summary: "A rolling loop over open ridge and pine shadow, with three overlooks and a good chance of seeing kestrels ride the afternoon wind.",
    highlights: [
      "Three signed ridge overlooks",
      "Kestrel and hawk sightings in late summer",
      "Sunset bench on the west arm"
    ],
    hazards: [
      "Exposed sections during thunderstorms",
      "Loose gravel on the final descent"
    ],
    facilities: [
      "Gravel parking, 14 spaces",
      "Vault toilet at the trailhead",
      "Trailhead kiosk with a route map"
    ]
  },
  {
    id: "granite-crown",
    name: "Granite Crown",
    region: "High Country",
    difficulty: "hard",
    type: "out-and-back",
    distanceKm: 13.2,
    elevationGainM: 780,
    duration: "6-7 h",
    season: "Jul-Sep",
    accessible: false,
    dogFriendly: false,
    summary: "A steep out-and-back to a granite crown, with a demanding final scramble and a 360-degree view that earns every switchback.",
    highlights: [
      "Granite summit with a full panorama",
      "Alpine wildflowers in mid-July",
      "Foundation of a historic fire lookout"
    ],
    hazards: [
      "Exposed scramble on the final block",
      "Afternoon thunderstorms build quickly",
      "Snowfields can linger into early July"
    ],
    facilities: [
      "Paved parking, 20 spaces",
      "Vault toilet at the trailhead",
      "Unstaffed emergency shelter below the summit"
    ]
  },
  {
    id: "fernbank-boardwalk",
    name: "Fernbank Boardwalk",
    region: "Mill Valley",
    difficulty: "easy",
    type: "loop",
    distanceKm: 1.8,
    elevationGainM: 12,
    duration: "45-60 min",
    season: "Year-round",
    accessible: true,
    dogFriendly: false,
    summary: "A fully boardwalked loop through a fern gully and cedar fen, built for wheelchairs, strollers, and slow mornings.",
    highlights: [
      "Raised boardwalk through sword fern",
      "Cedar fen viewing platform",
      "Interpretive panels on wetland ecology"
    ],
    hazards: [
      "Boardwalk edges are low; supervise small children",
      "The central opening has little shade at midday"
    ],
    facilities: [
      "Accessible parking, 6 spaces",
      "Accessible vault toilet",
      "Benches every 150 m"
    ]
  },
  {
    id: "larkspur-basin",
    name: "Larkspur Basin",
    region: "East Prairie",
    difficulty: "moderate",
    type: "loop",
    distanceKm: 6.7,
    elevationGainM: 180,
    duration: "2.5-3 h",
    season: "Apr-Nov",
    accessible: false,
    dogFriendly: true,
    summary: "A flower-filled loop around a shallow basin, best in late spring when larkspur and paintbrush crowd the meadow edges.",
    highlights: [
      "Larkspur and paintbrush meadows",
      "Low basin overlook at the south rim",
      "Shallow pond alive with amphibians in May"
    ],
    hazards: [
      "Muddy sections persist through spring",
      "Livestock graze the east half in late summer"
    ],
    facilities: [
      "Gravel parking, 16 spaces",
      "Vault toilet at the trailhead",
      "Stock tank; water is not for drinking"
    ]
  },
  {
    id: "juniper-draw",
    name: "Juniper Draw",
    region: "Dry Creek",
    difficulty: "moderate",
    type: "out-and-back",
    distanceKm: 7.4,
    elevationGainM: 260,
    duration: "3-3.5 h",
    season: "Apr-Oct",
    accessible: false,
    dogFriendly: true,
    summary: "A shady out-and-back into a juniper-lined draw, climbing gently to a spring-fed seep and a moss garden.",
    highlights: [
      "Old-growth juniper grove",
      "Spring-fed seep and moss garden",
      "Quiet morning birding along the draw"
    ],
    hazards: [
      "Loose rock around the seep",
      "Poison ivy along the lower draw"
    ],
    facilities: [
      "Gravel parking, 10 spaces",
      "No toilet on site",
      "Trail register at the gate"
    ]
  },
  {
    id: "meadowlark-rim",
    name: "Meadowlark Rim",
    region: "East Prairie",
    difficulty: "easy",
    type: "point-to-point",
    distanceKm: 4.6,
    elevationGainM: 90,
    duration: "1.5-2 h",
    season: "May-Oct",
    accessible: false,
    dogFriendly: true,
    summary: "An easy one-way walk along a grassy rim, with big sky, a short climb to a picnic knoll, and a second trailhead at the east gate.",
    highlights: [
      "Prairie wildflower bloom in May",
      "Picnic knoll with a long valley view",
      "Meadowlark song at first light"
    ],
    hazards: [
      "Fully exposed to sun and wind",
      "Ticks in tall grass during spring"
    ],
    facilities: [
      "Gravel parking at both trailheads",
      "Vault toilet at the west trailhead",
      "Two picnic tables on the knoll"
    ]
  },
  {
    id: "cedar-saddle",
    name: "Cedar Saddle",
    region: "North Bluffs",
    difficulty: "moderate",
    type: "point-to-point",
    distanceKm: 9.6,
    elevationGainM: 410,
    duration: "4-4.5 h",
    season: "Jun-Sep",
    accessible: false,
    dogFriendly: false,
    summary: "A one-way traverse from the north bluffs to a quiet cedar saddle, ending at a small backcountry camp.",
    highlights: [
      "Bluff-edge views over the hollow",
      "Old cedar grove at the saddle",
      "Small backcountry camp under the trees"
    ],
    hazards: [
      "No reliable water on the ridge",
      "Two unsigned junctions require map attention"
    ],
    facilities: [
      "Roadside parking at the north trailhead",
      "Backcountry camp, permit required",
      "Bear locker at the camp"
    ]
  },
  {
    id: "hollow-ridge-traverse",
    name: "Hollow Ridge Traverse",
    region: "High Country",
    difficulty: "hard",
    type: "point-to-point",
    distanceKm: 16.8,
    elevationGainM: 920,
    duration: "8-9 h",
    season: "Jul-Sep",
    accessible: false,
    dogFriendly: false,
    summary: "A long point-to-point traverse along the park's high ridge, with two alpine tarns, a car shuttle, and no easy exit.",
    highlights: [
      "Continuous walking along the high ridge",
      "Two alpine tarns below the crest",
      "Distant glacier views on clear days"
    ],
    hazards: [
      "No reliable water for 11 km",
      "Weather turns quickly above treeline",
      "No bailout route once committed"
    ],
    facilities: [
      "Parking at both trailheads",
      "Midpoint backcountry camp, permit required",
      "Bear locker at the midpoint camp"
    ]
  },
  {
    id: "ravens-tooth",
    name: "Raven's Tooth",
    region: "High Country",
    difficulty: "hard",
    type: "out-and-back",
    distanceKm: 11.4,
    elevationGainM: 1050,
    duration: "6.5-8 h",
    season: "Jul-Aug",
    accessible: false,
    dogFriendly: false,
    summary: "A strenuous out-and-back to a jagged tooth of rock, with a steep gully and a short class-3 step near the top.",
    highlights: [
      "Raven's Tooth spire above the cirque",
      "Class-3 step protected by a fixed handline",
      "Raven nesting cliffs in early summer"
    ],
    hazards: [
      "Rockfall in the gully",
      "Class-3 move with real exposure",
      "Snow and ice can persist until August"
    ],
    facilities: [
      "Gravel parking, 8 spaces",
      "No toilet on site",
      "Trail register at the trailhead"
    ]
  },
  {
    id: "ember-pass-traverse",
    name: "Ember Pass Traverse",
    region: "North Bluffs",
    difficulty: "hard",
    type: "point-to-point",
    distanceKm: 14.5,
    elevationGainM: 640,
    duration: "6-7 h",
    season: "Jun-Sep",
    accessible: false,
    dogFriendly: false,
    summary: "A point-to-point crossing of Ember Pass, linking the north bluffs to the high country through a burn-scarred forest.",
    highlights: [
      "Ember Pass saddle at the park boundary",
      "Regenerating burn forest and standing snags",
      "Long views west from the pass"
    ],
    hazards: [
      "Falling snags on windy days",
      "No water between the two trailheads",
      "A car shuttle is required"
    ],
    facilities: [
      "Parking at both trailheads",
      "No toilet on site",
      "Trail register at each end"
    ]
  }
];

use super::{
    APPROACH, DEPARTURE, LAUNCH, Native, Natives, PARK, Ped, Point, World, call, cells, distance,
    f, flag, nearby, on_foot, pursuit, road, vector,
};

const STEP: f32 = 0.08;
const SAMPLES: usize = 26;
const MISSION: u32 = 7;
const PACE: f32 = 0.2;
const PACES: usize = 21;
const HALTS: usize = 8;
/// How far from the player on foot cars are watched.
const NEAR: f32 = 70.;

pub(super) struct Vehicles {
    first: Ped,
    getaway: Option<Ped>,
    pub(super) current: Ped,
    pub(super) entering: Ped,
}

impl Vehicles {
    pub(super) fn read(n: &Natives<'_>, ped: Ped, first: Ped, getaway: Option<Ped>) -> Self {
        // The player can start boarding a different car before appearing in its seats.
        // Match the entry query used by IS_PED_GETTING_INTO_A_VEHICLE.
        Self {
            first,
            getaway,
            current: super::vehicle_of(n, ped),
            entering: call(n, Native::GetVehiclePedIsEntering, &[ped[0], ped[1], 1], 2),
        }
    }

    /// The player is in no car and boards none.
    pub(super) fn on_foot(&self) -> bool {
        self.current == [0; 2] && self.entering == [0; 2]
    }
}

struct Pending {
    car: Ped,
    height: f32,
    gap: f32,
}

struct Halt {
    car: Ped,
    from: [f32; 3],
    metres: f32,
}

pub(super) struct Lane {
    original: Ped,
    next: f32,
    looks: f32,
    halts: Vec<Halt>,
    cars: Vec<(Ped, [f32; 3])>,
    /// The title's list that `spot` fills. 0 until a script runs that can own it.
    set: u64,
    pending: Vec<Pending>,
    pub(super) cleared: std::collections::HashSet<Ped>,
}

impl Lane {
    pub(super) fn new(n: &Natives<'_>) -> Self {
        Self {
            original: call(n, Native::LastVehicle, &[], 2),
            next: 0.,
            looks: -super::WARMUP,
            halts: Vec::with_capacity(HALTS),
            cars: Vec::with_capacity(48),
            set: 0,
            pending: Vec::new(),
            cleared: Default::default(),
        }
    }

    pub(super) fn reserve(&mut self, n: &Natives<'_>, ped: Ped, own: &Vehicles, t: f32) {
        for Pending { car, height, gap } in self.pending.drain(..) {
            let removed =
                !flag(n, Native::DoesEntityExist, &car) || n.coords(car)[2] < height - 30.;
            if removed {
                self.cleared.insert(car);
            }
            tracing::info!(t, ?car, gap, removed, "Rush hour: lane");
        }
        if self.set == 0 && n.can_own() {
            self.set = number(n, Native::CreateItemSet, &[1]);
        }
        if t < self.next
            || !((DEPARTURE - 2.0..PARK).contains(&t)
                || (LAUNCH - 2.0..super::DURATION).contains(&t))
        {
            return;
        }
        self.next = t + STEP;
        let route = std::array::from_fn::<_, SAMPLES, _>(|i| {
            let time = t + i as f32 * STEP;
            road(if t < APPROACH {
                time.clamp(DEPARTURE, PARK)
            } else {
                time.max(LAUNCH)
            })
        });
        self.cars.clear();
        self.list(n, ped, own);
        let ahead = route[SAMPLES / 2].at;
        let radius =
            distance(ahead, route[0].at).max(distance(ahead, route[SAMPLES - 1].at)) + 10.;
        self.spot(n, ahead, radius, own);
        let mut scout = ped;
        for index in [SAMPLES / 2, SAMPLES - 1] {
            let Some(next) = self.driver_near(n, scout, route[index].at) else {
                break;
            };
            scout = next;
            self.list(n, scout, own);
        }
        for &(other, pos) in &self.cars {
            if !flag(n, Native::DoesEntityExist, &other) {
                continue;
            }
            let velocity = crate::route::unpack(call(
                n,
                Native::GetEntityVelocity,
                &[other[0], other[1], u32::MAX as u64],
                2,
            ));
            if intercepts(&route, pos, velocity) {
                self.pending
                    .extend(lift(n, ped, own, other, pos, route[0].at));
            }
        }
    }

    pub(super) fn cross(
        &mut self,
        n: &Natives<'_>,
        ped: Ped,
        at: [f32; 3],
        own: &Vehicles,
        t: f32,
    ) {
        if t < self.looks {
            return;
        }
        self.looks = t + STEP;
        let [x, y, z] = at;
        self.cars.clear();
        self.list(n, ped, own);
        self.spot(n, at, NEAR, own);
        for goal in [
            [x + 40., y, z],
            [x - 40., y, z],
            [x, y + 40., z],
            [x, y - 40., z],
        ] {
            if let Some(driver) = self.driver_near(n, ped, goal) {
                self.list(n, driver, own);
            }
        }
        let way = way(t, at);
        let mut stops = Vec::new();
        for &(other, pos) in &self.cars {
            // A move queued by reserve is deferred. The car can still be here on this tick.
            if distance(pos, at) > NEAR
                || self.pending.iter().any(|pending| pending.car == other)
                || !flag(n, Native::DoesEntityExist, &other)
            {
                continue;
            }
            let car = Car::read(n, other, pos);
            let halted = self.halts.iter().any(|halt| halt.car == other);
            if let Some(metres) = car.room(&way, halted) {
                stops.push((metres, other, pos, car.speed));
            } else if car.blocks(&way) {
                self.pending.extend(lift(n, ped, own, other, pos, at));
            }
        }
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        stops.truncate(HALTS);
        self.halts.retain(|halt| {
            let stays = stops.iter().any(|stop| stop.1 == halt.car);
            if !stays {
                call(n, Native::ResumeVehicle, &halt.car, 0);
            }
            stays
        });
        for (metres, car, pos, speed) in stops {
            let halt = match self.halts.iter_mut().find(|halt| halt.car == car) {
                Some(halt) => {
                    let metres = distance(halt.from, pos) + metres;
                    if metres > halt.metres - 0.5 {
                        continue;
                    }
                    halt.metres = metres;
                    halt
                }
                None => {
                    tracing::info!(t, metres, kmh = speed * 3.6, "Rush hour: a car stops");
                    self.halts.push(Halt {
                        car,
                        from: pos,
                        metres,
                    });
                    self.halts.last_mut().unwrap()
                }
            };
            let args = [car[0], car[1], f(halt.metres), u64::from(u32::MAX), 0, 0];
            call(n, Native::HaltVehicle, &args, 0);
        }
    }

    pub(super) fn resume(&mut self, n: &Natives<'_>) {
        for halt in self.halts.drain(..) {
            call(n, Native::ResumeVehicle, &halt.car, 0);
        }
    }

    /// Gives the title its list back, which "Run again" would otherwise leave behind.
    pub(super) fn release(&mut self, n: &Natives<'_>) {
        let set = std::mem::take(&mut self.set);
        if set != 0 && flag(n, Native::IsItemSetValid, &[set]) && n.can_own() {
            call(n, Native::DestroyItemSet, &[set], 0);
        }
    }

    fn list(&mut self, n: &Natives<'_>, near: Ped, own: &Vehicles) {
        nearby(n, near, Native::NearbyVehicles, |other| self.push(n, other, own));
    }

    /// Every vehicle within `radius` metres of `at` right now. The title's own list of the cars near a person holds only
    /// a few and is renewed up to 0.8 s apart: parked cars fill it in the city, and on the motorway that is 70 m.
    fn spot(&mut self, n: &Natives<'_>, at: [f32; 3], radius: f32, own: &Vehicles) {
        const VEHICLES: u64 = 2;
        let set = self.set;
        // The list goes when the script that owns it ends.
        if set == 0 || !flag(n, Native::IsItemSetValid, &[set]) {
            self.set = 0;
            return;
        }
        call(n, Native::ClearItemSet, &[set], 0);
        let [xy, z] = vector(at);
        call(n, Native::EntitiesNearPoint, &[xy, z, f(radius), set, VEHICLES], 1);
        for index in 0..number(n, Native::ItemSetSize, &[set]).min(256) {
            let item = number(n, Native::ItemInSet, &[index, set]);
            if item == 0 {
                continue;
            }
            let other = call(n, Native::EntityFromItem, &[item], 2);
            if other != [0; 2]
                && flag(n, Native::DoesEntityExist, &other)
                && flag(n, Native::IsVehicle, &other)
            {
                self.push(n, other, own);
            }
        }
    }

    fn push(&mut self, n: &Natives<'_>, other: Ped, own: &Vehicles) {
        if other != own.first
            && Some(other) != own.getaway
            && other != own.current
            && other != own.entering
            && other != self.original
            && !self.cars.iter().any(|&(id, _)| id == other)
        {
            self.cars.push((other, n.coords(other)));
        }
    }

    fn driver_near(&self, n: &Natives<'_>, from: Ped, goal: [f32; 3]) -> Option<Ped> {
        let mut best = distance(n.coords(from), goal);
        let mut driver = None;
        for &(car, pos) in &self.cars {
            let d = distance(pos, goal);
            if d < best {
                let next = call(n, Native::DriverOfVehicle, &car, 2);
                if next != [0; 2] && next != from && flag(n, Native::DoesEntityExist, &next) {
                    best = d;
                    driver = Some(next);
                }
            }
        }
        driver
    }
}

fn number(n: &Natives<'_>, native: Native, args: &[u64]) -> u64 {
    u64::from(call(n, native, args, 1)[0] as u32)
}

fn lift(
    n: &Natives<'_>,
    ped: Ped,
    own: &Vehicles,
    car: Ped,
    pos: [f32; 3],
    from: [f32; 3],
) -> Option<Pending> {
    let Some(occupants) = ambient(n, ped, car) else {
        tracing::info!(?car, ?pos, gap = distance(from, pos), "Rush hour: a car in the lane has to stay");
        return None;
    };
    tracing::info!(
        ?car,
        ?pos,
        ?occupants,
        player = ?ped,
        current = ?own.current,
        entering = ?own.entering,
        "Rush hour: clearing a lane"
    );
    let [x, y, z] = pos;
    let [xy, below] = super::vector([x, y, z - 65.]);
    call(
        n,
        Native::SetEntityCoordsNoOffsetDeferred,
        &[car[0], car[1], xy, below, 1, 1, 0, f(-1.)],
        0,
    );
    Some(Pending {
        car,
        height: z,
        gap: distance(from, pos),
    })
}

fn way(t: f32, at: [f32; 3]) -> [[f32; 3]; PACES] {
    let leg = if t < PARK - 1. {
        on_foot
    } else {
        pursuit::target
    };
    let now = leg(t);
    std::array::from_fn(|i| {
        let ahead = i as f32 * PACE;
        let to = leg(t + ahead);
        let off = (1. - ahead / 2.).max(0.);
        std::array::from_fn(|k| to[k] + (at[k] - now[k]) * off)
    })
}

struct Car {
    at: [f32; 3],
    forward: [f32; 2],
    speed: f32,
    front: f32,
    rear: f32,
    side: f32,
}

impl Car {
    fn read(n: &Natives<'_>, car: Ped, at: [f32; 3]) -> Self {
        let mut low = cells(&[]);
        let mut high = cells(&[]);
        let model = call(n, Native::GetEntityModel, &car, 1)[0] & 0xffff_ffff;
        let corners = [low.0.as_mut_ptr() as u64, high.0.as_mut_ptr() as u64];
        call(
            n,
            Native::ModelDimensions,
            &[model, corners[0], corners[1]],
            0,
        );
        let corner = |c: &crate::script_hook::Cells| crate::route::unpack([c.0[0], c.0[1]]);
        let ([left, back, _], [right, front, _]) = (corner(&low), corner(&high));
        let [vx, vy, _] = crate::route::unpack(call(
            n,
            Native::GetEntityVelocity,
            &[car[0], car[1], u32::MAX as u64],
            2,
        ));
        let (s, c) = n.heading(car).sin_cos();
        let speed = vx.hypot(vy);
        let backwards = speed > 0.5 && vy * c - vx * s < 0.;
        let (front, rear) = if backwards {
            (-back, front)
        } else {
            (front, -back)
        };
        Self {
            at,
            forward: if speed > 0.5 {
                [vx / speed, vy / speed]
            } else {
                [-s, c]
            },
            speed,
            front: front.max(1.),
            rear: rear.max(1.),
            side: right.max(-left).max(0.5),
        }
    }

    fn sees(&self, to: [f32; 3]) -> Option<(f32, f32)> {
        let [x, y, z] = std::array::from_fn(|i| to[i] - self.at[i]);
        let [u, v] = self.forward;
        (z.abs() < 3.).then_some((x * u + y * v, (y * u - x * v).abs()))
    }

    fn room(&self, way: &[[f32; 3]], halted: bool) -> Option<f32> {
        if !halted && self.speed < 0.5 {
            return None;
        }
        let mut meets = halted;
        let mut nearest = f32::INFINITY;
        for (i, &to) in way.iter().enumerate() {
            let Some((along, aside)) = self.sees(to) else {
                continue;
            };
            let gap = along - self.front;
            if gap < -0.3 || aside > self.side + 1.2 {
                continue;
            }
            nearest = nearest.min(gap);
            if !halted {
                let when = i as f32 * PACE;
                let reaches = (gap - 1.) / self.speed - 0.7;
                let clears = (along + self.rear + 1.) / self.speed + 0.7;
                meets |= (reaches..clears).contains(&when);
            }
        }
        (meets && nearest.is_finite()).then_some((nearest - 1.6).max(0.))
    }

    fn blocks(&self, way: &[[f32; 3]]) -> bool {
        self.speed < 0.5
            && way.iter().take(16).any(|&to| {
                self.sees(to).is_some_and(|(along, aside)| {
                    (-self.rear - 0.3..self.front + 0.3).contains(&along) && aside < self.side + 0.3
                })
            })
    }
}

fn intercepts(route: &[Point], [x, y, z]: [f32; 3], [vx, vy, vz]: [f32; 3]) -> bool {
    route.iter().enumerate().any(|(i, p)| {
        let dt = i as f32 * STEP;
        if (z + dt * vz - p.at[2]).abs() > 3. {
            return false;
        }
        let dx = x + dt * vx - p.at[0];
        let dy = y + dt * vy - p.at[1];
        if dx * dx + dy * dy > 100. {
            return false;
        }
        let [u, v] = p.velocity;
        let speed = u.hypot(v);
        if speed < 1. {
            return dx.hypot(dy) < 4.5;
        }
        let along = (dx * u + dy * v) / speed;
        let lateral = (dy * u - dx * v) / speed;
        (-5.5..9.).contains(&along) && lateral.abs() < 2.95
    })
}

fn ambient(n: &Natives<'_>, ped: Ped, car: Ped) -> Option<Vec<(i32, Ped)>> {
    let mission = |entity: Ped| call(n, Native::PopulationType, &entity, 1)[0] as u32 == MISSION;
    if mission(car) {
        return None;
    }
    let seats = call(n, Native::PassengerCapacity, &car, 1)[0] as i32;
    // SeatOccupant (+0x4aae900) only reads seat + 1 below 16, including the driver.
    // Leave the car in place if we cannot account for every passenger.
    if !(0..16).contains(&seats) {
        return None;
    }
    let mut occupants = Vec::new();
    for seat in -1..seats {
        let person = call(n, Native::SeatOccupant, &[car[0], car[1], seat as u64], 2);
        if person == [0; 2] || !flag(n, Native::DoesEntityExist, &person) {
            continue;
        }
        if person == ped || flag(n, Native::IsPlayer, &person) || mission(person) {
            return None;
        }
        occupants.push((seat, person));
    }
    Some(occupants)
}
